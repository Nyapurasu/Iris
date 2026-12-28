//! [`Remotes`]: every remote server Arke talks to, and the phones on this PC (`mtp.rs`), behind
//! one blocking API for background threads. Keeps one SFTP connection per server (reconnecting once if it dropped), the
//! passwords typed this session, and a download cache for previews and opened files.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use iris_core::remote::{RemoteUrl, Scheme};
use iris_core::{Entry, EntryKind};
use parking_lot::Mutex;
use sha2::Digest as _;

use crate::creds::SecretStore;
use crate::dav::{DavClient, Transport};
use crate::error::{HostKey, RemoteError, RemoteResult};
use crate::ftp::Client as Ftp;
use crate::known_hosts::KnownHosts;
use crate::mtp::{Device, Portable};
use crate::sftp::{self, SftpConn, SshAuth};

/// One SFTP request (listing a folder may take a while on slow links).
const OP_TIMEOUT: Duration = Duration::from_secs(60);
/// One chunk of a transfer.
const CHUNK_TIMEOUT: Duration = Duration::from_secs(30);
/// Transfer chunk size.
const CHUNK: usize = 256 * 1024;
/// Largest file downloaded for a preview.
pub const PREVIEW_MAX: u64 = 32 * 1024 * 1024;

/// Receives transfer progress; called on the transferring thread.
pub trait TransferSink {
    /// Stop as soon as possible.
    fn cancelled(&self) -> bool;
    /// `n` more bytes moved.
    fn add_bytes(&self, n: u64);
}

/// Reject growth before it consumes unbounded scratch space. The caller
/// checks the remaining bytes as well, so truncated downloads cannot publish.
struct ExactDownload<'a> {
    output: &'a mut dyn io::Write,
    remaining: u64,
}

impl io::Write for ExactDownload<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Remote file grew during transfer",
            ));
        }
        let n = self.output.write(bytes)?;
        self.remaining -= n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

/// Ignores progress, never cancels.
pub struct NoProgress;

impl TransferSink for NoProgress {
    fn cancelled(&self) -> bool {
        false
    }
    fn add_bytes(&self, _: u64) {}
}

/// Where Remotes keeps things.
pub struct RemotesConfig {
    /// Trusted SSH host keys; `None` keeps them in memory (tests).
    pub known_hosts: Option<PathBuf>,
    /// Download cache for previews and opened files (under `%TEMP%`).
    pub cache_dir: PathBuf,
    /// Remembered passwords.
    pub secrets: Arc<dyn SecretStore>,
    /// HTTP for WebDAV.
    pub transport: Arc<dyn Transport>,
    /// Phones and other portable devices (`wpd.rs`; a fake in tests).
    pub portable: Arc<dyn Portable>,
}

type Slot = Arc<tokio::sync::Mutex<Option<Arc<SftpConn>>>>;

#[derive(Default)]
struct FtpSlot {
    idle: Option<Ftp>,
    legacy: crate::ftp::Legacy,
}

/// One source recorded before a cross-filesystem move, removed only after publication.
pub struct MoveSource {
    url: RemoteUrl,
    size: u64,
    modified: Option<SystemTime>,
    directory: bool,
    tag: Option<String>,
}

/// All remote servers (see the module docs).
pub struct Remotes {
    /// Runs SSH; `None` only if the OS refused the worker threads (SFTP then reports an error).
    rt: Option<tokio::runtime::Runtime>,
    known: Arc<KnownHosts>,
    secrets: Arc<dyn SecretStore>,
    transport: Arc<dyn Transport>,
    portable: Arc<dyn Portable>,
    cache_dir: PathBuf,
    fetching: Mutex<HashMap<PathBuf, std::sync::Weak<Mutex<()>>>>,
    /// Passwords typed this session, by origin.
    session: Mutex<HashMap<String, String>>,
    /// SFTP key files, by origin.
    key_files: Mutex<HashMap<String, PathBuf>>,
    /// Origins where the user explicitly allowed unencrypted HTTP or FTP sign-in.
    insecure: Mutex<HashSet<String>>,
    conns: Mutex<HashMap<String, Slot>>,
    ftp: Mutex<HashMap<String, Arc<Mutex<FtpSlot>>>>,
}

async fn timed<T>(limit: Duration, fut: impl Future<Output = RemoteResult<T>>) -> RemoteResult<T> {
    tokio::time::timeout(limit, fut)
        .await
        .unwrap_or(Err(RemoteError::Timeout))
}

/// A remote name as a Windows file name (characters Windows refuses become `_`).
pub fn local_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    while out.ends_with(['.', ' ']) {
        out.pop();
    }
    if out.is_empty() || iris_core::path::validate_file_name(&out).is_err() {
        out.insert(0, '_');
    }
    out
}

impl Remotes {
    /// Starts the runtime for SSH (two worker threads, idle until used). Touches no network.
    pub fn new(config: RemotesConfig) -> Arc<Self> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("remote-io")
            .enable_all()
            .build()
            .inspect_err(|e| log::error!("cannot start the SSH runtime: {e}"))
            .ok();
        Arc::new(Self {
            rt,
            known: Arc::new(KnownHosts::new(config.known_hosts)),
            secrets: config.secrets,
            transport: config.transport,
            portable: config.portable,
            cache_dir: config.cache_dir,
            fetching: Mutex::default(),
            session: Mutex::default(),
            key_files: Mutex::default(),
            insecure: Mutex::default(),
            conns: Mutex::default(),
            ftp: Mutex::default(),
        })
    }

    /// Runs a future on the SSH runtime from a background thread.
    fn block_on<T>(&self, fut: impl Future<Output = RemoteResult<T>>) -> RemoteResult<T> {
        debug_assert!(
            !iris_core::fs::is_ui_thread(),
            "remote I/O on the UI thread"
        );
        match &self.rt {
            Some(rt) => rt.block_on(fut),
            None => Err(RemoteError::Server("SSH is unavailable".into())),
        }
    }

    /// Uses this private key for the server (`None`: password or agent).
    pub fn set_key_file(&self, url: &RemoteUrl, key_file: Option<PathBuf>) {
        let mut keys = self.key_files.lock();
        match key_file {
            Some(path) => keys.insert(url.origin(), path),
            None => keys.remove(&url.origin()),
        };
    }

    /// Allows (or takes back) sending the password over HTTP or FTP to this location. Keyed by
    /// origin like passwords are; a private address is not trusted by itself, so this is per
    /// location, never per network.
    pub fn set_insecure_allowed(&self, url: &RemoteUrl, allowed: bool) {
        if allowed {
            self.insecure.lock().insert(url.origin());
        } else {
            self.insecure.lock().remove(&url.origin());
            self.ftp.lock().remove(&url.origin());
        }
    }

    /// Whether the user allowed unencrypted sign-in to this location.
    pub fn insecure_allowed(&self, url: &RemoteUrl) -> bool {
        self.insecure.lock().contains(&url.origin())
    }

    fn auth(&self, url: &RemoteUrl) -> SshAuth {
        let origin = url.origin();
        let typed = self.session.lock().get(&origin).cloned();
        SshAuth {
            secret: typed.or_else(|| self.secrets.load(url)),
            key_file: self.key_files.lock().get(&origin).cloned(),
        }
    }

    /// Trusts a host key from now on (after the user confirmed it).
    pub fn trust(&self, key: &HostKey) -> std::io::Result<()> {
        self.known.trust(key)
    }

    /// Signs in with `secret` (password, or the key file's passphrase), checking it by opening
    /// `url`. On success the secret is kept for this session, and saved in Credential Manager
    /// when `remember` is set. On failure nothing changes.
    pub fn sign_in(
        &self,
        url: &RemoteUrl,
        secret: Option<String>,
        remember: bool,
    ) -> RemoteResult<Entry> {
        let origin = url.origin();
        let previous = {
            let mut session = self.session.lock();
            match &secret {
                Some(s) => session.insert(origin.clone(), s.clone()),
                None => session.remove(&origin),
            }
        };
        self.disconnect(url);
        let result = self.stat(url);
        match (&result, &secret) {
            (Ok(_), Some(secret)) if remember => self.secrets.save(url, secret),
            (Ok(_), _) => {}
            (Err(_), _) => {
                let mut session = self.session.lock();
                match previous {
                    Some(p) => session.insert(origin, p),
                    None => session.remove(&origin),
                };
            }
        }
        result
    }

    /// Forgets the server: session password, saved password and open connection.
    pub fn forget(&self, url: &RemoteUrl) {
        self.session.lock().remove(&url.origin());
        self.secrets.forget(url);
        self.disconnect(url);
    }

    /// Closes idle connections and invalidates the slots held by active operations.
    pub fn disconnect(&self, url: &RemoteUrl) {
        self.conns.lock().remove(&url.origin());
        self.ftp.lock().remove(&url.origin());
    }

    // Never hold a pool lock over network I/O. Interrupted transfers must not leave a
    // pending completion response for the next command. Never retry a write.
    fn with_ftp<T>(
        &self,
        url: &RemoteUrl,
        reuse: bool,
        op: impl FnOnce(&mut Ftp) -> RemoteResult<T>,
    ) -> RemoteResult<T> {
        let slot = Arc::clone(self.ftp.lock().entry(url.origin()).or_default());
        let (idle, legacy) = {
            let mut held = slot.lock();
            (held.idle.take(), held.legacy)
        };
        let mut conn = if let Some(mut conn) = idle
            && conn.alive()
        {
            conn
        } else {
            Ftp::connect(
                url,
                self.auth(url).secret.as_deref(),
                self.insecure_allowed(url),
                legacy,
            )?
        };
        let result = op(&mut conn)?;
        if reuse && !conn.discard {
            let mut held = slot.lock();
            held.legacy = conn.legacy();
            held.idle = Some(conn);
        }
        Ok(result)
    }

    fn slot(&self, url: &RemoteUrl) -> Slot {
        Arc::clone(self.conns.lock().entry(url.origin()).or_default())
    }

    #[expect(
        clippy::significant_drop_tightening,
        reason = "The slot stays locked while connecting, so concurrent requests share one connection"
    )]
    async fn conn(&self, url: &RemoteUrl) -> RemoteResult<Arc<SftpConn>> {
        let slot = self.slot(url);
        let mut held = slot.lock().await;
        if let Some(conn) = held.as_ref().filter(|c| !c.is_closed()) {
            return Ok(Arc::clone(conn));
        }
        let auth = self.auth(url);
        log::info!("connecting to {}", url.origin());
        let conn = Arc::new(sftp::connect(url, &auth, Arc::clone(&self.known)).await?);
        *held = Some(Arc::clone(&conn));
        Ok(conn)
    }

    /// A lost reply may follow a committed mutation. Never replay that request.
    fn with_sftp_once<T, F, Fut>(&self, url: &RemoteUrl, op: F) -> RemoteResult<T>
    where
        F: FnOnce(Arc<SftpConn>) -> Fut,
        Fut: Future<Output = RemoteResult<T>>,
    {
        self.block_on(async {
            let conn = self.conn(url).await?;
            let result = timed(OP_TIMEOUT, op(Arc::clone(&conn))).await;
            if result.as_ref().is_err_and(RemoteError::is_connection) {
                let slot = self.slot(url);
                let mut held = slot.lock().await;
                if held
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &conn))
                {
                    held.take();
                }
            }
            result
        })
    }

    /// Only read-only requests may reconnect and repeat.
    fn with_sftp<T, F, Fut>(&self, url: &RemoteUrl, op: F) -> RemoteResult<T>
    where
        F: Fn(Arc<SftpConn>) -> Fut,
        Fut: Future<Output = RemoteResult<T>>,
    {
        match self.with_sftp_once(url, &op) {
            Err(e) if e.is_connection() => self.with_sftp_once(url, op),
            other => other,
        }
    }

    fn dav(&self, url: &RemoteUrl) -> DavClient {
        DavClient::new(
            url,
            self.auth(url).secret,
            Arc::clone(&self.transport),
            self.insecure_allowed(url),
        )
    }

    /// The phones and other portable devices connected now.
    pub fn portable_devices(&self) -> RemoteResult<Vec<Device>> {
        self.portable.devices()
    }

    /// Lists a folder: the items whose names are [`plain_name`]s, the others skipped (and
    /// logged).
    pub fn list(&self, url: &RemoteUrl) -> RemoteResult<Vec<Entry>> {
        let mut entries = self.list_as_given(url)?;
        entries.retain(|entry| {
            let plain = plain_name(&entry.name);
            if !plain {
                log::warn!("{}: skipped an item listed as {:?}", url.host, &*entry.name);
            }
            plain
        });
        Ok(entries)
    }

    /// The folder's items as the server or device gives them.
    fn list_as_given(&self, url: &RemoteUrl) -> RemoteResult<Vec<Entry>> {
        if url.scheme.is_ftp() {
            return self.with_ftp(url, true, |c| c.list(url));
        }
        if url.scheme.is_mtp() {
            let objects = self.portable.list(&url.host, &url.path)?;
            return Ok(objects.iter().map(crate::mtp::Object::entry).collect());
        }
        if url.scheme.is_dav() {
            return self.dav(url).list(&url.path);
        }
        let path = url.path.clone();
        self.with_sftp(url, |c| {
            let path = path.clone();
            async move { c.list(&path).await }
        })
    }

    /// One item.
    pub fn stat(&self, url: &RemoteUrl) -> RemoteResult<Entry> {
        if url.scheme.is_ftp() {
            return self.with_ftp(url, true, |c| c.stat(url));
        }
        if url.scheme.is_mtp() {
            return Ok(self.portable.stat(&url.host, &url.path)?.entry());
        }
        if url.scheme.is_dav() {
            return self.dav(url).stat(&url.path);
        }
        let path = url.path.clone();
        self.with_sftp(url, |c| {
            let path = path.clone();
            async move { c.stat(&path).await }
        })
    }

    /// Up to `len` bytes from the start of a file (text previews).
    pub fn read_head(&self, url: &RemoteUrl, len: u64) -> RemoteResult<Vec<u8>> {
        if url.scheme.is_ftp() {
            let mut out = Vec::new();
            self.with_ftp(url, false, |c| {
                c.download(url, &mut out, Some(len), &NoProgress)
            })?;
            return Ok(out);
        }
        if url.scheme.is_mtp() {
            let mut out = Vec::new();
            self.portable
                .read(&url.host, &url.path, &mut out, len, &NoProgress)?;
            return Ok(out);
        }
        if url.scheme.is_dav() {
            return self.dav(url).read_head(&url.path, len);
        }
        let path = url.path.clone();
        self.with_sftp(url, |c| {
            let path = path.clone();
            async move { c.read_head(&path, len).await }
        })
    }

    /// Restore the source date after a successful copy. Devices and DAV have no
    /// portable setter. Metadata is best effort and never unpublishes transferred data.
    pub fn restore_date(&self, url: &RemoteUrl, modified: Option<SystemTime>) {
        let Some(time) = modified else {
            return;
        };
        if url.scheme.is_ftp() {
            let _ = self.with_ftp(url, true, |c| c.set_modified(&url.path, time));
        } else if !url.scheme.is_mtp() && !url.scheme.is_dav() {
            let path = url.path.clone();
            let _ = self.with_sftp_once(url, |c| async move { c.set_modified(&path, time).await });
        }
    }

    /// Creates a folder.
    pub fn mkdir(&self, url: &RemoteUrl) -> RemoteResult<()> {
        if url.scheme.is_ftp() {
            return self.with_ftp(url, true, |c| c.mkdir(url));
        }
        if url.scheme.is_mtp() {
            return Err(RemoteError::ReadOnly);
        }
        if url.scheme.is_dav() {
            return self.dav(url).mkdir(&url.path);
        }
        let path = url.path.clone();
        self.with_sftp_once(url, |c| {
            let path = path.clone();
            async move { c.mkdir(&path).await }
        })
    }

    /// Creates an empty file; fails if the name is taken.
    /// Returns the confirmed leaf, or None for a successful FTP store
    /// whose exact leaf cannot be safely identified.
    pub fn create_empty(&self, url: &RemoteUrl) -> RemoteResult<Option<String>> {
        let name = url.name().ok_or(RemoteError::Denied)?.to_owned();
        if url.scheme.is_mtp() {
            return Err(RemoteError::ReadOnly);
        }
        if url.scheme.is_ftp() {
            return self.with_ftp(url, true, |c| c.create_empty(url));
        }
        if url.scheme.is_dav() {
            let dav = self.dav(url);
            // Also guard against servers that ignore conditional requests.
            return match dav.stat(&url.path) {
                Ok(_) => Err(RemoteError::Exists),
                Err(RemoteError::NotFound) => dav.create_empty(&url.path).map(|()| Some(name)),
                Err(e) => Err(e),
            };
        }
        let path = url.path.clone();
        self.with_sftp_once(url, |c| {
            let path = path.clone();
            async move {
                // SFTP v3 can return a generic failure for a name collision.
                match c.stat(&path).await {
                    Ok(_) => Err(RemoteError::Exists),
                    Err(RemoteError::NotFound) => c.create_empty(&path).await,
                    Err(error) => Err(error),
                }
            }
        })
        .map(|()| Some(name))
    }

    /// Renames or moves on the same server; never replaces an existing item.
    pub fn rename(&self, from: &RemoteUrl, to: &RemoteUrl) -> RemoteResult<()> {
        if from.scheme.is_ftp() {
            return self.with_ftp(from, true, |c| c.rename(from, to));
        }
        if from.scheme.is_mtp() {
            return Err(RemoteError::ReadOnly);
        }
        if from.scheme.is_dav() {
            let is_dir = self.stat(from)?.is_dir_like();
            return self.dav(from).rename(&from.path, &to.path, is_dir);
        }
        let (a, b) = (from.path.clone(), to.path.clone());
        self.with_sftp_once(from, |c| {
            let (a, b) = (a.clone(), b.clone());
            async move { c.rename(&a, &b).await }
        })
    }

    /// Capture the version before reading. Collections on WebDAV have no empty-only delete.
    pub fn move_source(&self, url: &RemoteUrl, entry: &Entry) -> RemoteResult<MoveSource> {
        if url.is_root() || url.scheme.is_mtp() || matches!(entry.kind, EntryKind::Link { .. }) {
            return Err(RemoteError::Denied);
        }
        let directory = entry.kind == EntryKind::Dir;
        let tag = if !directory && url.scheme.is_dav() {
            Some(self.dav(url).move_tag(&url.path, entry)?)
        } else {
            if !directory && entry.modified.is_none() {
                return Err(RemoteError::Server(
                    "Unknown source version. Use Copy instead.".into(),
                ));
            }
            None
        };
        Ok(MoveSource {
            url: url.clone(),
            size: entry.size,
            modified: entry.modified,
            directory,
            tag,
        })
    }

    /// Never walk the source tree again. A late arrival must survive the move.
    pub fn remove_transferred(
        &self,
        source: MoveSource,
        sink: &dyn TransferSink,
    ) -> RemoteResult<()> {
        let MoveSource {
            url,
            size,
            modified,
            directory,
            tag,
        } = source;
        if sink.cancelled() {
            return Err(RemoteError::Cancelled);
        }
        if let Some(tag) = tag {
            return self.dav(&url).delete_version(&url.path, tag);
        }
        if url.scheme.is_dav() {
            return Ok(());
        }
        let now = if url.scheme.is_ftp() {
            self.with_ftp(&url, true, |c| c.mutation_entry(&url))?
        } else {
            self.stat(&url)?
        };
        if (directory && now.kind != EntryKind::Dir)
            || (!directory
                && (now.kind != EntryKind::File || now.size != size || now.modified != modified))
        {
            return Err(RemoteError::Server(
                "Source changed during transfer. Original kept.".into(),
            ));
        }
        if sink.cancelled() {
            return Err(RemoteError::Cancelled);
        }
        self.remove_one(&url, directory)
    }

    /// Deletes permanently (folders with everything in them). There is no recycle bin on a
    /// server: the caller must have confirmed.
    pub fn delete(&self, url: &RemoteUrl, sink: &dyn TransferSink) -> RemoteResult<()> {
        if url.scheme.is_ftp() && url.is_root() {
            return Err(RemoteError::Denied);
        }
        if url.scheme.is_mtp() {
            return Err(RemoteError::ReadOnly);
        }
        let entry = if url.scheme.is_ftp() {
            self.with_ftp(url, true, |c| c.mutation_entry(url))?
        } else {
            self.stat(url)?
        };
        if url.scheme.is_dav() {
            return self
                .dav(url)
                .delete(&url.path, entry.kind == EntryKind::Dir);
        }
        self.delete_tree(url, &entry, sink)
    }

    fn delete_tree(
        &self,
        url: &RemoteUrl,
        entry: &Entry,
        sink: &dyn TransferSink,
    ) -> RemoteResult<()> {
        if sink.cancelled() {
            return Err(RemoteError::Cancelled);
        }
        // A link is removed itself, never followed into.
        if entry.kind == EntryKind::Dir {
            for child in self.list(url)? {
                let Some(inside) = child_url(url, &child.name) else {
                    return Err(RemoteError::Server(format!(
                        "unexpected item name {:?}",
                        &*child.name
                    )));
                };
                self.delete_tree(&inside, &child, sink)?;
            }
        }
        self.remove_one(url, entry.kind == EntryKind::Dir)
    }

    fn remove_one(&self, url: &RemoteUrl, directory: bool) -> RemoteResult<()> {
        if url.scheme.is_ftp() {
            return self.with_ftp(url, true, |c| c.remove(url, directory));
        }
        self.with_sftp_once(url, |c| {
            let path = url.path.clone();
            async move {
                if directory {
                    c.remove_dir(&path).await
                } else {
                    c.remove_file(&path).await
                }
            }
        })
    }

    /// Downloads one file to `dest` (created or replaced). On failure or cancel the partial
    /// file is removed.
    pub fn download_file(
        &self,
        url: &RemoteUrl,
        dest: &Path,
        sink: &dyn TransferSink,
    ) -> RemoteResult<()> {
        let mut out = std::fs::File::create(dest)?;
        let result = self.download_to(url, &mut out, sink);
        drop(out);
        if result.is_err() {
            let _ = std::fs::remove_file(dest);
        }
        result
    }

    /// Stream exactly the listed number of bytes. Link listings describe the
    /// link itself, so an explicit copy of a link cannot use its listed length.
    pub fn download_entry(
        &self,
        url: &RemoteUrl,
        entry: &Entry,
        out: &mut dyn io::Write,
        sink: &dyn TransferSink,
    ) -> RemoteResult<()> {
        if entry.kind != EntryKind::File {
            return self.download_to(url, out, sink);
        }
        let mut bounded = ExactDownload {
            output: out,
            remaining: entry.size,
        };
        self.download_to(url, &mut bounded, sink)?;
        if bounded.remaining != 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Remote file was shorter than listed",
            )
            .into());
        }
        Ok(())
    }

    /// Streams one file into `out`, in order, as it arrives. Stops when `sink` says cancel or
    /// `out` fails (its error is returned). Nothing is cached.
    pub fn download_to(
        &self,
        url: &RemoteUrl,
        out: &mut dyn std::io::Write,
        sink: &dyn TransferSink,
    ) -> RemoteResult<()> {
        if url.scheme.is_ftp() {
            return self.with_ftp(url, true, |c| c.download(url, out, None, sink));
        }
        if url.scheme.is_mtp() {
            return self
                .portable
                .read(&url.host, &url.path, out, u64::MAX, sink)
                .map(|_| ());
        }
        if url.scheme.is_dav() {
            let mut last = 0u64;
            return self.dav(url).download(&url.path, out, &mut |got| {
                sink.add_bytes(got - last);
                last = got;
                !sink.cancelled()
            });
        }
        let path = url.path.clone();
        let mut file = self.with_sftp(url, |c| {
            let path = path.clone();
            async move { c.open(&path).await }
        })?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            if sink.cancelled() {
                return Err(RemoteError::Cancelled);
            }
            let n = self.block_on(timed(CHUNK_TIMEOUT, sftp::read_chunk(&mut file, &mut buf)))?;
            if n == 0 {
                return Ok(());
            }
            out.write_all(&buf[..n])?;
            sink.add_bytes(n as u64);
        }
    }

    /// Uploads `len` bytes from `reader` to `url`, replacing a file of that name (callers pick
    /// free names first). `source` is only for messages.
    pub fn upload_file(
        &self,
        source: &Path,
        url: &RemoteUrl,
        reader: &mut dyn std::io::Read,
        len: u64,
        sink: &dyn TransferSink,
    ) -> RemoteResult<()> {
        let _ = source;
        if url.scheme.is_ftp() {
            return self.with_ftp(url, true, |c| c.upload(url, reader, len, sink));
        }
        if url.scheme.is_mtp() {
            return Err(RemoteError::ReadOnly);
        }
        if url.scheme.is_dav() {
            let mut last = 0u64;
            return self.dav(url).upload(&url.path, reader, len, &mut |sent| {
                sink.add_bytes(sent - last);
                last = sent;
                !sink.cancelled()
            });
        }
        let path = url.path.clone();
        let mut file = self.with_sftp_once(url, |c| {
            let path = path.clone();
            async move { c.create(&path).await }
        })?;
        let mut buf = vec![0u8; CHUNK];
        let mut sent = 0;
        let result = loop {
            if sink.cancelled() {
                break Err(RemoteError::Cancelled);
            }
            let n = match reader.read(&mut buf) {
                Ok(n) => n,
                Err(error) => break Err(error.into()),
            };
            if n == 0 {
                if sent == len {
                    break Ok(());
                }
                break Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Source changed during upload",
                )
                .into());
            }
            sent += n as u64;
            if sent > len {
                break Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Source changed during upload",
                )
                .into());
            }
            if let Err(e) = self.block_on(timed(
                CHUNK_TIMEOUT,
                sftp::write_chunk(&mut file, &buf[..n]),
            )) {
                break Err(e);
            }
            sink.add_bytes(n as u64);
        };
        let closed = self.block_on(timed(CHUNK_TIMEOUT, sftp::finish(file)));
        let result = result.and(closed);
        if result.is_err() {
            // Don't leave half a file behind.
            let _ = self.with_sftp_once(url, |c| {
                let path = path.clone();
                async move { c.remove_file(&path).await }
            });
        }
        result
    }

    /// A local copy of a remote file in the download cache, fetched only if the server's copy
    /// changed (size or time). For previews and for opening in other apps.
    pub fn fetch(&self, url: &RemoteUrl, max: u64) -> RemoteResult<PathBuf> {
        // Separate server names that fold to the same Windows leaf. Serialize
        // only identical downloads, and recheck metadata after waiting.
        let digest = sha2::Sha256::digest(url.to_string().as_bytes());
        let dir = self.cache_dir.join(iris_core::format::hex(&digest[..8]));
        let slot = {
            let mut slots = self.fetching.lock();
            slots.retain(|_, s| s.strong_count() != 0);
            let weak = slots.entry(dir.clone()).or_default();
            let handle = weak.upgrade().unwrap_or_else(|| {
                let slot = Arc::new(Mutex::new(()));
                *weak = Arc::downgrade(&slot);
                slot
            });
            drop(slots);
            handle
        };
        let _guard = slot.lock();
        let entry = self.stat(url)?;
        if entry.is_dir_like() {
            return Err(RemoteError::Server("not a file".into()));
        }
        if entry.size > max {
            return Err(RemoteError::TooLarge);
        }
        std::fs::create_dir_all(&dir)?;
        let local = dir.join(local_name(&entry.name));
        if let Ok(meta) = std::fs::metadata(&local)
            && meta.len() == entry.size
            && same_time(meta.modified().ok(), entry.modified)
        {
            mark_used(&local);
            return Ok(local);
        }
        let mut part = tempfile::NamedTempFile::new_in(&dir)?;
        self.download_entry(url, &entry, part.as_file_mut(), &NoProgress)?;
        let latest = self.stat(url)?;
        if latest.kind != entry.kind
            || latest.modified != entry.modified
            || latest.size != entry.size
        {
            return Err(RemoteError::Server(
                "Remote file changed during download".into(),
            ));
        }
        if let Some(time) = entry.modified {
            part.as_file().set_modified(time)?;
        }
        part.persist(&local).map_err(|e| e.error)?;
        Ok(local)
    }

    /// Whole file into memory, through the cache (image previews, archive listings).
    pub fn read(&self, url: &RemoteUrl, max: u64) -> RemoteResult<Vec<u8>> {
        let local = self.fetch(url, max.min(PREVIEW_MAX))?;
        Ok(std::fs::read(local)?)
    }

    /// The download cache folder.
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Whether this server speaks WebDAV.
    pub const fn is_dav(url: &RemoteUrl) -> bool {
        matches!(url.scheme, Scheme::Dav | Scheme::Davs)
    }
}

/// Sets a cached copy's last access time to now: the app prunes the cache by when a copy was
/// last used (#529), and Windows doesn't always keep that time itself. Best effort.
fn mark_used(path: &Path) {
    if let Ok(file) = std::fs::File::options().write(true).open(path) {
        let _ = file.set_times(std::fs::FileTimes::new().set_accessed(SystemTime::now()));
    }
}

/// Whether `name`, as a server or device listed it, names one item in its folder: not empty, not
/// `.` or `..`, with no `/`, `\` or NUL that would make it a path.
#[must_use]
pub fn plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

/// The item `name` directly inside the folder `parent`; `None` when it would be anywhere else.
fn child_url(parent: &RemoteUrl, name: &str) -> Option<RemoteUrl> {
    let child = parent.join(name);
    let inside = plain_name(name)
        && child
            .parent()
            .is_some_and(|p| p.path == parent.path && child.path != parent.path);
    inside.then_some(child)
}

/// Only reuse a known, unchanged timestamp.
fn same_time(a: Option<SystemTime>, b: Option<SystemTime>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a == b,
        // Unknown on the server: always fetch again.
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A transport that is never used: these tests touch no network.
    struct NoHttp;

    impl Transport for NoHttp {
        fn send(
            &self,
            _: crate::dav::Request<'_>,
            _: &mut dyn std::io::Write,
            _: crate::dav::Progress<'_>,
        ) -> RemoteResult<u16> {
            Err(RemoteError::Server("no http".into()))
        }
    }

    /// What a folder holds is one level down from it, whatever names a server sends: one that
    /// would be a path, or no name at all, is no item of the folder.
    #[test]
    fn a_folders_items_are_inside_it() {
        let dir = RemoteUrl::from_path(Path::new("sftp://u@h/home/u/docs")).unwrap();
        let child = |name: &str| child_url(&dir, name).map(|u| u.path);
        assert_eq!(child("a.txt").as_deref(), Some("/home/u/docs/a.txt"));
        assert_eq!(child("..").as_deref(), None);
        assert_eq!(child(".").as_deref(), None);
        assert_eq!(child("").as_deref(), None);
        assert_eq!(child("../../etc").as_deref(), None);
        assert_eq!(child("sub/x").as_deref(), None);
        assert_eq!(child(r"sub\x").as_deref(), None);
        let root = RemoteUrl::from_path(Path::new("sftp://u@h/")).unwrap();
        assert_eq!(child_url(&root, "a").map(|u| u.path).as_deref(), Some("/a"));
    }

    #[test]
    fn remote_names_become_valid_windows_names() {
        assert_eq!(local_name("report.txt"), "report.txt");
        assert_eq!(local_name("a:b?c"), "a_b_c");
        assert_eq!(local_name("trailing. "), "trailing");
        assert_eq!(local_name("CON"), "_CON");
        assert_eq!(local_name(""), "_");
    }

    #[test]
    fn plain_http_is_allowed_per_origin_and_can_be_taken_back() {
        let hub = Remotes::new(RemotesConfig {
            known_hosts: None,
            cache_dir: std::env::temp_dir().join("arke-hub-insecure-test"),
            secrets: Arc::new(crate::creds::NoSecrets),
            transport: Arc::new(NoHttp),
            portable: Arc::new(crate::mtp::NoDevices),
        });
        let nas = RemoteUrl::from_path(Path::new("http://u@10.0.0.5/files")).unwrap();
        let other_user = RemoteUrl::from_path(Path::new("http://v@10.0.0.5/")).unwrap();
        let other_host = RemoteUrl::from_path(Path::new("http://u@10.0.0.6/")).unwrap();
        assert!(!hub.insecure_allowed(&nas));
        hub.set_insecure_allowed(&nas, true);
        assert!(
            hub.insecure_allowed(&nas.with_path("/other")),
            "any folder of it"
        );
        assert!(!hub.insecure_allowed(&other_user));
        assert!(!hub.insecure_allowed(&other_host));
        hub.set_insecure_allowed(&nas, false);
        assert!(!hub.insecure_allowed(&nas));
    }

    #[test]
    fn changed_times_never_reuse_an_old_copy() {
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        assert!(same_time(Some(t), Some(t)));
        assert!(!same_time(Some(t), Some(t + Duration::from_millis(900))));
        assert!(!same_time(Some(t), Some(t + Duration::from_secs(5))));
        assert!(!same_time(Some(t), None));
    }
}
