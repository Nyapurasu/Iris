//! Passive FTP and explicit FTPS. One control connection per operation, reused when idle.
//! A failed or interrupted transfer discards its control stream (a final reply may be pending).

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use iris_core::remote::{RemoteUrl, Scheme};
use iris_core::{Entry, EntryKind};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName};

use crate::{RemoteError as Error, RemoteResult as Result, TransferSink};
/// The addresses of a host name. The system's lookup has no time limit of its own, so it runs on a
/// thread that is left behind when it takes longer than `limit`.
fn resolve(host: &str, port: u16, limit: Duration) -> Result<Vec<SocketAddr>> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let (tx, rx) = flume::bounded(1);
    let name = host.to_owned();
    let spawned = std::thread::Builder::new()
        .name("ftp-resolve".into())
        .spawn(move || {
            let found: io::Result<Vec<SocketAddr>> = (name.as_str(), port)
                .to_socket_addrs()
                .map(Iterator::collect);
            let _ = tx.send(found);
        });
    if let Err(err) = spawned {
        log::warn!("ftp: no thread to look up {host}: {err}");
        return Err(Error::NoSuchHost(host.to_owned()));
    }
    match rx.recv_timeout(limit) {
        Ok(Ok(addrs)) => Ok(addrs),
        Ok(Err(err)) => {
            log::info!("ftp: {host} not found: {err}");
            Err(Error::NoSuchHost(host.to_owned()))
        }
        Err(_) => Err(Error::Timeout),
    }
}

mod listing;

const TIMEOUT: Duration = Duration::from_secs(25);
const MAX_LIST: u64 = 256 * 1024 * 1024;
const MAX_LIST_LINE: u64 = 64 * 1024;
const MAX_LIST_ENTRIES: usize = 1_000_000;

pub(crate) type Legacy = Option<&'static encoding_rs::Encoding>;

fn system_encoding() -> Legacy {
    #[cfg(windows)]
    {
        // SAFETY: GetACP has no preconditions. The system may also be configured for UTF-8.
        let codepage = unsafe { windows::Win32::Globalization::GetACP() };
        match codepage {
            932 => Some(encoding_rs::SHIFT_JIS),
            936 => Some(encoding_rs::GBK),
            949 => Some(encoding_rs::EUC_KR),
            950 => Some(encoding_rs::BIG5),
            874 | 1250..=1258 => {
                encoding_rs::Encoding::for_label(format!("windows-{codepage}").as_bytes())
            }
            _ => None,
        }
    }
    #[cfg(not(windows))]
    None
}

fn legacy_encoding(bytes: &[u8], preferred: Legacy) -> Legacy {
    [preferred, Some(encoding_rs::GBK)]
        .into_iter()
        .flatten()
        .find(|enc| {
            enc.decode_without_bom_handling_and_without_replacement(bytes)
                .is_some_and(|text| {
                    !text.contains(['\u{fffd}'])
                        && !text.chars().any(|c| matches!(c, '\u{80}'..='\u{9f}'))
                        && enc.encode(&text).0.as_ref() == bytes
                })
        })
}

/// Keep one wire line, never an extra copy of the complete directory or its decoded text.
// Until the first non-UTF-8 line, entry names still contain the exact wire
// bytes. Reinterpret those in place once, without retaining the listing twice.
fn decode_legacy<'a>(
    bytes: &'a [u8],
    enc: &'static encoding_rs::Encoding,
) -> Result<std::borrow::Cow<'a, str>> {
    let text = enc
        .decode_without_bom_handling_and_without_replacement(bytes)
        .ok_or_else(invalid)?;
    if !bytes.is_ascii() && enc.encode(&text).0.as_ref() != bytes {
        return Err(invalid());
    }
    Ok(text)
}

fn stream_listing(input: impl BufRead, modern: bool, legacy: &mut Legacy) -> Result<Vec<Entry>> {
    stream_with_encoding(input, modern, legacy, system_encoding())
}

fn stream_with_encoding(
    mut input: impl BufRead,
    modern: bool,
    legacy: &mut Legacy,
    preferred: Legacy,
) -> Result<Vec<Entry>> {
    let mut total = 0u64;
    let mut line = Vec::new();
    let mut entries: Vec<Entry> = Vec::new();
    loop {
        line.clear();
        let n = Read::by_ref(&mut input)
            .take(MAX_LIST_LINE + 1)
            .read_until(b'\n', &mut line)
            .map_err(network)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if n as u64 > MAX_LIST_LINE || total > MAX_LIST {
            return Err(Error::TooLarge);
        }
        let bytes = line.strip_suffix(b"\n").unwrap_or(&line);
        let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
        if bytes.is_empty() {
            continue;
        }
        let decoded;
        let text = if legacy.is_none()
            && let Ok(text) = std::str::from_utf8(bytes)
        {
            text
        } else {
            let encoding = if let Some(enc) = *legacy {
                enc
            } else {
                let enc = legacy_encoding(bytes, preferred).ok_or_else(invalid)?;
                for entry in &mut entries {
                    if entry.name.is_ascii() {
                        continue;
                    }
                    let name = decode_legacy(entry.name.as_bytes(), enc)?;
                    if !crate::hub::plain_name(&name) || name.chars().any(char::is_control) {
                        return Err(invalid());
                    }
                    entry.name = std::sync::Arc::from(name.as_ref());
                }
                *legacy = Some(enc);
                enc
            };
            decoded = decode_legacy(bytes, encoding)?;
            decoded.as_ref()
        };
        if let Some(entry) = listing::parse_line(text, modern)? {
            if entries.len() == MAX_LIST_ENTRIES {
                return Err(Error::TooLarge);
            }
            entries.push(entry);
        }
    }
    Ok(entries)
}
const MAX_REPLY: u64 = 64 * 1024;

fn invalid() -> Error {
    Error::Server("Invalid FTP response".into())
}

fn network(e: io::Error) -> Error {
    match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Error::Timeout,
        _ => Error::Lost,
    }
}

fn socket(addr: SocketAddr) -> Result<TcpStream> {
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(network)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    Ok(stream)
}

struct Tls {
    host: ServerName<'static>,
    config: Arc<ClientConfig>,
}

impl Tls {
    fn new(host: &str) -> Result<Self> {
        static ROOTS: OnceLock<Arc<RootCertStore>> = OnceLock::new();
        let roots = ROOTS.get_or_init(|| {
            let mut store = RootCertStore::empty();
            store.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
            Arc::new(store)
        });
        let config = ClientConfig::builder()
            .with_root_certificates(Arc::clone(roots))
            .with_no_client_auth();
        Ok(Self {
            host: ServerName::try_from(host.to_owned()).map_err(|_err| Error::Certificate)?,
            config: Arc::new(config),
        })
    }

    fn wrap(&self, mut tcp: TcpStream) -> Result<Stream> {
        let mut conn = ClientConnection::new(Arc::clone(&self.config), self.host.clone())
            .map_err(|_err| Error::Certificate)?;
        conn.complete_io(&mut tcp).map_err(|e| {
            if e.kind() == io::ErrorKind::InvalidData {
                Error::Certificate
            } else {
                network(e)
            }
        })?;
        Ok(Stream::Secure(Box::new(StreamOwned::new(conn, tcp))))
    }
}

enum Stream {
    Plain(TcpStream),
    Secure(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf),
            Self::Secure(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(buf),
            Self::Secure(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Secure(s) => s.flush(),
        }
    }
}

struct Reply(u16, String);

impl Reply {
    fn expect(&self, codes: &[u16]) -> Result<()> {
        if codes.contains(&self.0) {
            return Ok(());
        }
        Err(match self.0 {
            421 | 425 | 426 => Error::Lost,
            530 | 532 => Error::LoginFailed,
            550 | 553 => Error::Denied,
            _ => Error::Server(format!("FTP {}", self.0)),
        })
    }
}

fn reply(reader: &mut impl BufRead) -> Result<Reply> {
    let mut limited = reader.take(MAX_REPLY);
    let mut line = Vec::new();
    let mut end: Option<[u8; 4]> = None;
    let mut facts = None;
    loop {
        line.clear();
        if limited.read_until(b'\n', &mut line).map_err(network)? == 0 {
            return Err(Error::Lost);
        }
        if let Some(prefix) = end {
            if !line.starts_with(&prefix) {
                if &prefix == b"211 " && line.trim_ascii().eq_ignore_ascii_case(b"MFMT") {
                    facts = Some("MFMT".to_owned());
                }
                // RFC 3659: the useful MLST line is inside a multi-line 250 reply.
                if &prefix == b"250 " && line.starts_with(b" ") && facts.is_none() {
                    facts = Some(
                        String::from_utf8_lossy(&line)
                            .trim_end_matches(['\r', '\n'])
                            .to_owned(),
                    );
                }
                continue;
            }
        } else if line.get(3) == Some(&b'-') {
            end = Some([line[0], line[1], line[2], b' ']);
            continue;
        }
        let text = String::from_utf8_lossy(&line);
        let code = text
            .get(..3)
            .and_then(|s| s.parse().ok())
            .ok_or_else(invalid)?;
        return Ok(Reply(code, facts.unwrap_or_else(|| text.into_owned())));
    }
}

// Only accept an unambiguous server-assigned name within the requested
// directory. Do not rename anything if a server omits the STOU name.
fn unique_leaf<'a>(url: &RemoteUrl, response: &'a str) -> Option<&'a str> {
    let field = response.get(4..)?.trim_end_matches(['\r', '\n']);
    let field = field
        .strip_suffix(')')
        .and_then(|f| f.rsplit_once('('))
        .map_or(field, |(_, inside)| inside);
    let (label, value) = field.split_once(':')?;
    if !label.trim().eq_ignore_ascii_case("file")
        && !label.trim().eq_ignore_ascii_case("unique file name")
    {
        return None;
    }
    let value = value.trim_start();
    let path = value
        .strip_prefix('"')
        .and_then(|quoted| quoted.strip_suffix('"'))
        .unwrap_or(value);
    if path.chars().any(char::is_control) {
        return None;
    }
    let leaf = path.rsplit('/').next()?;
    if !crate::hub::plain_name(leaf) || !leaf.starts_with(url.name()?) || leaf.contains('\u{fffd}')
    {
        return None;
    }
    (path == leaf || url.parent()?.join(leaf).path == path).then_some(leaf)
}

fn passive_port(response: &Reply) -> Result<u16> {
    let body = response
        .1
        .split_once('(')
        .and_then(|(_, s)| s.split_once(')'))
        .ok_or_else(invalid)?
        .0;
    let port = if response.0 == 229 {
        let delim = body.chars().next().ok_or_else(invalid)?;
        let fields: Vec<_> = body.split(delim).collect();
        let ["", "", "", port, ""] = fields.as_slice() else {
            return Err(invalid());
        };
        port.parse().map_err(|_err| invalid())?
    } else {
        let parts: Vec<_> = body
            .split(',')
            .map(|n| n.trim().parse::<u8>())
            .collect::<std::result::Result<_, _>>()
            .map_err(|_err| invalid())?;
        let [_, _, _, _, hi, lo] = parts.as_slice() else {
            return Err(invalid());
        };
        u16::from_be_bytes([*hi, *lo])
    };
    if port == 0 {
        return Err(invalid());
    }
    Ok(port)
}

pub(crate) struct Client {
    control: BufReader<Stream>,
    peer: SocketAddr,
    tls: Option<Tls>,
    legacy: Legacy,
    mlst_disabled: bool,
    mfmt: Option<bool>,
    pub(crate) discard: bool,
    directory: Option<Directory>,
}

/// One recent directory per idle connection. A miss never authorizes a write.
struct Directory {
    path: String,
    read: Instant,
    entries: std::collections::HashMap<Arc<str>, Entry>,
}

impl Directory {
    fn lookup(&self, path: &str, name: &str) -> Option<Entry> {
        if self.path != path || self.read.elapsed() >= Duration::from_secs(2) {
            return None;
        }
        self.entries.get(name).cloned()
    }
}

impl Client {
    pub(crate) fn connect(
        url: &RemoteUrl,
        password: Option<&str>,
        allow_plain: bool,
        legacy: Legacy,
    ) -> Result<Self> {
        if url.scheme == Scheme::Ftp && !allow_plain && (url.user.is_some() || password.is_some()) {
            return Err(Error::Insecure);
        }
        let user = url.user.as_deref().unwrap_or("anonymous");
        let password = password.unwrap_or_else(|| {
            if user.eq_ignore_ascii_case("anonymous") {
                "iris@"
            } else {
                ""
            }
        });
        let mut addresses = resolve(&url.host, url.port, Duration::from_secs(10))?.into_iter();
        let tcp = addresses
            .find_map(|a| socket(a).ok())
            .ok_or_else(|| Error::Unreachable(url.host.clone()))?;
        let mut client = Self {
            peer: tcp.peer_addr()?,
            control: BufReader::new(Stream::Plain(tcp)),
            tls: None,
            legacy,
            mlst_disabled: false,
            mfmt: None,
            discard: false,
            directory: None,
        };
        let greeting = reply(&mut client.control)?;
        let greeting = if greeting.0 == 120 {
            reply(&mut client.control)?
        } else {
            greeting
        };
        greeting.expect(&[220, 230])?;
        if url.scheme == Scheme::Ftps {
            client.command("AUTH TLS")?.expect(&[234])?;
            let tls = Tls::new(&url.host)?;
            let Stream::Plain(tcp) = client.control.into_inner() else {
                return Err(invalid());
            };
            client.control = BufReader::new(tls.wrap(tcp)?);
            client.tls = Some(tls);
        }
        if greeting.0 != 230 || client.tls.is_some() {
            let login = client.command(&format!("USER {user}"))?;
            if login.0 == 331 {
                client
                    .command(&format!("PASS {password}"))?
                    .expect(&[230, 202])?;
            } else {
                login.expect(&[230])?;
            }
        }
        if client.tls.is_some() {
            client.command("PBSZ 0")?.expect(&[200])?;
            client.command("PROT P")?.expect(&[200])?;
        }
        client.command("TYPE I")?.expect(&[200])?;
        let _ = client.command("OPTS UTF8 ON")?;
        Ok(client)
    }

    fn command(&mut self, line: &str) -> Result<Reply> {
        if line.contains(char::is_control) {
            return Err(Error::Denied);
        }
        let stream = self.control.get_mut();
        if let Some(encoding) = self.legacy
            && !line.starts_with("PASS ")
            && !line.starts_with("USER ")
        {
            let (bytes, _, failed) = encoding.encode(line);
            if failed {
                return Err(Error::Denied);
            }
            stream.write_all(&bytes).map_err(network)?;
        } else {
            stream.write_all(line.as_bytes()).map_err(network)?;
        }
        stream.write_all(b"\r\n").map_err(network)?;
        stream.flush().map_err(network)?;
        reply(&mut self.control)
    }

    pub(crate) fn alive(&mut self) -> bool {
        self.command("NOOP").is_ok_and(|r| r.0 == 200)
    }

    pub(crate) fn legacy(&self) -> Legacy {
        self.legacy
    }

    fn start(&mut self, cmd: &str) -> Result<Option<Stream>> {
        Ok(self.start_with_reply(cmd)?.map(|(stream, _)| stream))
    }

    fn start_with_reply(&mut self, cmd: &str) -> Result<Option<(Stream, Reply)>> {
        let mut r = self.command("EPSV")?;
        if r.0 != 229 && self.peer.is_ipv4() {
            r = self.command("PASV")?;
            r.expect(&[227])?;
        } else {
            r.expect(&[229])?;
        }
        // Never connect to an address advertised in PASV. Use the control peer even behind NAT.
        let tcp = socket(SocketAddr::new(self.peer.ip(), passive_port(&r)?))?;
        let status = self.command(cmd)?;
        if cmd.starts_with("MLSD") && matches!(status.0, 500..=504 | 550) {
            return Ok(None);
        }
        status.expect(&[125, 150])?;
        match &self.tls {
            None => Ok(Some((Stream::Plain(tcp), status))),
            Some(tls) => Ok(Some((tls.wrap(tcp)?, status))),
        }
    }

    fn finish(&mut self, stream: Stream) -> Result<()> {
        self.finish_reply(stream).map(|_| ())
    }

    fn finish_reply(&mut self, mut stream: Stream) -> Result<Reply> {
        if let Stream::Secure(s) = &mut stream {
            s.conn.send_close_notify();
            s.flush().map_err(network)?;
            // Drain the peer's close_notify and any post-handshake tickets before dropping
            // the socket. Windows may otherwise reset an upload that still has unread data.
            if s.read(&mut [0]).map_err(network)? != 0 {
                return Err(invalid());
            }
        }
        drop(stream);
        let response = reply(&mut self.control)?;
        response.expect(&[226, 250])?;
        Ok(response)
    }

    // A preview may need just a few bytes. Ask the server to release its file handle
    // and drain only in-flight TLS records. This connection is never pooled again.
    fn abort(&mut self, data: &mut Stream) {
        let control = self.control.get_mut();
        let _ = control
            .write_all(b"ABOR\r\n")
            .and_then(|()| control.flush());
        if let Stream::Secure(s) = data {
            let _ = s.sock.set_read_timeout(Some(Duration::from_millis(500)));
            s.conn.send_close_notify();
            let _ = s.flush();
            let _ = io::copy(&mut s.take(1024 * 1024), &mut io::sink());
        }
    }

    pub(crate) fn list(&mut self, url: &RemoteUrl) -> Result<Vec<Entry>> {
        self.directory = None;
        let entries = self.read_directory(url)?;
        if entries.len() <= 8192 {
            self.directory = Some(Directory {
                path: url.path.clone(),
                read: Instant::now(),
                entries: entries
                    .iter()
                    .map(|entry| (std::sync::Arc::clone(&entry.name), entry.clone()))
                    .collect(),
            });
        }
        Ok(entries)
    }

    fn read_directory(&mut self, url: &RemoteUrl) -> Result<Vec<Entry>> {
        let (data, modern) = if let Some(data) = self.start(&format!("MLSD {}", url.path))? {
            (data, true)
        } else {
            match self.start(&format!("LIST {}", url.path)) {
                Ok(Some(data)) => (data, false),
                Err(Error::Denied) if url.path != "/" => {
                    // Some servers only list the current directory. This connection must not
                    // return to the pool with an altered working directory.
                    self.discard = true;
                    self.command(&format!("CWD {}", url.path))?.expect(&[250])?;
                    if let Some(data) = self.start("MLSD")? {
                        (data, true)
                    } else {
                        (self.start("LIST")?.ok_or_else(invalid)?, false)
                    }
                }
                Err(error) => return Err(error),
                Ok(None) => return Err(invalid()),
            }
        };
        let mut buf = BufReader::new(data);
        let result = stream_listing(&mut buf, modern, &mut self.legacy);
        if result.is_err() {
            self.discard = true;
            return result;
        }
        self.finish(buf.into_inner())?;
        result
    }

    pub(crate) fn stat(&mut self, url: &RemoteUrl) -> Result<Entry> {
        let Some(parent) = url.parent() else {
            self.command("CWD /")?.expect(&[250])?;
            return Ok(Entry::new("/", EntryKind::Dir, 0, None, 0));
        };
        let name = url.name().ok_or(Error::NotFound)?;
        if let Some(entry) = self
            .directory
            .as_ref()
            .and_then(|dir| dir.lookup(&parent.path, name))
        {
            return Ok(entry);
        }
        if !self.mlst_disabled && self.legacy.is_none() {
            let response = self.command(&format!("MLST {}", url.path))?;
            match response.0 {
                250 => {
                    if let Some(entry) = listing::mlst(&response.1, name) {
                        return Ok(entry);
                    }
                }
                500 | 502 | 504 => self.mlst_disabled = true,
                // Some servers restrict MLST independently of LIST.
                501 | 550 | 553 => {}
                _ => response.expect(&[250])?,
            }
        }
        self.list(&parent)?
            .into_iter()
            .find(|e| Some(e.name.as_ref()) == url.name())
            .ok_or(Error::NotFound)
    }

    /// For destructive operations, check the directory entry itself. MLST can
    /// follow a link and a cached folder may have been replaced since the read.
    pub(crate) fn mutation_entry(&mut self, url: &RemoteUrl) -> Result<Entry> {
        self.directory = None;
        let parent = url.parent().ok_or(Error::Denied)?;
        self.read_directory(&parent)?
            .into_iter()
            .find(|entry| Some(entry.name.as_ref()) == url.name())
            .ok_or(Error::NotFound)
    }

    fn require_free(&mut self, url: &RemoteUrl) -> Result<()> {
        // 550 can also mean "permission denied". Only a successful listing
        // without the name can authorize an upload or rename.
        match self.mutation_entry(url) {
            Ok(_) => Err(Error::Exists),
            Err(Error::NotFound) => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn rename(&mut self, from: &RemoteUrl, to: &RemoteUrl) -> Result<()> {
        if from.is_root() || !from.same_origin(to) {
            return Err(Error::Denied);
        }
        self.require_free(to)?;
        self.command(&format!("RNFR {}", from.path))?
            .expect(&[350])?;
        self.command(&format!("RNTO {}", to.path))?.expect(&[250])
    }

    /// Ask about MFMT once on the first upload, never while loading a directory.
    pub(crate) fn set_modified(&mut self, path: &str, time: std::time::SystemTime) -> Result<()> {
        if self.mfmt.is_none() {
            let feat = self.command("FEAT")?;
            self.mfmt = Some(feat.0 == 211 && feat.1 == "MFMT");
        }
        if self.mfmt != Some(true) {
            return Ok(());
        }
        let Ok(timestamp) = jiff::Timestamp::try_from(time) else {
            return Ok(());
        };
        let stamp = timestamp.strftime("%Y%m%d%H%M%S");
        let response = self.command(&format!("MFMT {stamp} {path}"))?;
        if matches!(response.0, 500..=504) {
            self.mfmt = Some(false);
        }
        self.directory = None;
        response.expect(&[213, 250])
    }

    pub(crate) fn mkdir(&mut self, url: &RemoteUrl) -> Result<()> {
        self.directory = None;
        let status = self.command(&format!("MKD {}", url.path))?;
        if status.0 == 550 && self.stat(url).is_ok() {
            return Err(Error::Exists);
        }
        status.expect(&[257, 250])
    }

    pub(crate) fn remove(&mut self, url: &RemoteUrl, dir: bool) -> Result<()> {
        self.directory = None;
        if url.is_root() {
            return Err(Error::Denied);
        }
        let verb = if dir { "RMD" } else { "DELE" };
        self.command(&format!("{verb} {}", url.path))?
            .expect(&[250])
    }

    pub(crate) fn download(
        &mut self,
        url: &RemoteUrl,
        dest: &mut dyn Write,
        limit: Option<u64>,
        sink: &dyn TransferSink,
    ) -> Result<()> {
        if sink.cancelled() {
            return Err(Error::Cancelled);
        }
        let mut data = self
            .start(&format!("RETR {}", url.path))?
            .ok_or_else(invalid)?;
        let mut remaining = limit.unwrap_or(u64::MAX);
        let mut buf = vec![0; 128 * 1024];
        loop {
            if sink.cancelled() {
                self.abort(&mut data);
                return Err(Error::Cancelled);
            }
            if remaining == 0 {
                self.abort(&mut data);
                return Ok(());
            }
            let n = Read::by_ref(&mut data)
                .take(remaining)
                .read(&mut buf)
                .map_err(network)?;
            if n == 0 {
                break;
            }
            dest.write_all(&buf[..n])?;
            remaining -= n as u64;
            sink.add_bytes(n as u64);
        }
        self.finish(data)
    }

    /// STOU is the only FTP store that guarantees a fresh object. Never fall
    /// back to STOR or APPE, even when a listing just said the name was free.
    pub(crate) fn create_empty(&mut self, url: &RemoteUrl) -> Result<Option<String>> {
        let parent = url.parent().ok_or(Error::Denied)?;
        self.directory = None;
        let before = self.read_directory(&parent)?;
        if before
            .iter()
            .any(|entry| Some(entry.name.as_ref()) == url.name())
        {
            return Err(Error::Exists);
        }
        let (stream, response) = self
            .start_with_reply(&format!("STOU {}", url.path))?
            .ok_or_else(invalid)?;
        let completed = self.finish_reply(stream)?;
        // A positive completion means the server has stored the file. An
        // unverified name must neither cause a replay nor start a rename.
        let name = match (
            unique_leaf(url, &response.1),
            unique_leaf(url, &completed.1),
        ) {
            (Some(first), Some(last)) if first != last => return Ok(None),
            (Some(name), _) | (_, Some(name)) => name,
            (None, None) => return Ok(None),
        };
        if before.iter().any(|entry| entry.name.as_ref() == name) {
            return Ok(None);
        }
        let actual = parent.join(name);
        match self.mutation_entry(&actual) {
            Ok(created) if created.size == 0 && created.kind == EntryKind::File => {
                Ok(Some(name.to_owned()))
            }
            Ok(_) | Err(Error::NotFound) => Ok(None),
            Err(_) => {
                // The follow-up listing may have interrupted the control channel.
                self.discard = true;
                Ok(None)
            }
        }
    }

    pub(crate) fn upload(
        &mut self,
        url: &RemoteUrl,
        reader: &mut dyn Read,
        len: u64,
        sink: &dyn TransferSink,
    ) -> Result<()> {
        if sink.cancelled() {
            return Err(Error::Cancelled);
        }
        // The shell publishes staged uploads by rename. Never truncate an existing destination.
        self.require_free(url)?;
        let mut stream = self
            .start(&format!("STOR {}", url.path))?
            .ok_or_else(invalid)?;
        let mut buf = vec![0; 128 * 1024];
        let mut remaining = len;
        loop {
            if sink.cancelled() {
                self.abort(&mut stream);
                return Err(Error::Cancelled);
            }
            let n = reader.read(&mut buf)?;
            if n as u64 > remaining || (n == 0 && remaining != 0) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Source changed during upload",
                )
                .into());
            }
            if n == 0 {
                break;
            }
            stream.write_all(&buf[..n]).map_err(network)?;
            remaining -= n as u64;
            sink.add_bytes(n as u64);
        }
        self.finish(stream)
    }
}

#[test]
fn legacy_names_must_round_trip_on_the_same_connection() {
    let cyrillic = Some(encoding_rs::WINDOWS_1251);
    let bytes = encoding_rs::WINDOWS_1251.encode("папка").0;
    assert_eq!(legacy_encoding(&bytes, cyrillic), cyrillic);
    let bytes = encoding_rs::GBK.encode("目录").0;
    assert_eq!(legacy_encoding(&bytes, None), Some(encoding_rs::GBK));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_gbk_detection_keeps_all_wire_names_distinct() {
        let raw = b"type=file; \xc3\xa9\r\ntype=file; \xc4\xbf\xc2\xbc\r\ntype=file; \xa8\xa6\r\n";
        let mut legacy = None;
        let entries =
            stream_with_encoding(&raw[..], true, &mut legacy, Some(encoding_rs::GBK)).unwrap();
        assert_eq!(
            entries.iter().map(|e| &*e.name).collect::<Vec<_>>(),
            ["茅", "目录", "é"]
        );
        assert_eq!(
            legacy.unwrap().encode(&entries[0].name).0.as_ref(),
            b"\xc3\xa9"
        );
    }
    #[test]
    fn already_signed_in_greeting_skips_credentials() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url =
            RemoteUrl::parse_input(&format!("ftp://{}/", listener.local_addr().unwrap())).unwrap();
        let server = std::thread::spawn(move || {
            let mut reader = BufReader::new(listener.accept().unwrap().0);
            reader
                .get_mut()
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            reader.get_mut().write_all(b"230 Ready!\r\n").unwrap();
            for command in ["TYPE I", "OPTS UTF8 ON"] {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(line.trim(), command);
                reader.get_mut().write_all(b"200 OK\r\n").unwrap();
            }
        });
        let _client = Client::connect(&url, None, false, None).unwrap();
        server.join().unwrap();
    }

    fn unique_store_reply(start: &'static str, end: &'static str, expected: Option<&str>) {
        use std::net::TcpListener;
        let expect_listing = expected.is_some();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut control = BufReader::new(listener.accept().unwrap().0);
            for (command, response, contents) in [
                ("MLSD /docs", "150 Listing", ""),
                ("STOU /docs/draft.txt", start, ""),
                (
                    "MLSD /docs",
                    "150 Listing",
                    "type=file;size=42; draft.txt\r\ntype=file;size=0; draft.txt.1\r\n",
                ),
            ] {
                let mut line = String::new();
                control.read_line(&mut line).unwrap();
                assert_eq!(line, "EPSV\r\n");
                let data = TcpListener::bind("127.0.0.1:0").unwrap();
                let port = data.local_addr().unwrap().port();
                write!(control.get_mut(), "229 (|||{port}|)\r\n").unwrap();
                let mut socket = data.accept().unwrap().0;
                line.clear();
                control.read_line(&mut line).unwrap();
                assert_eq!(line.trim_end(), command);
                write!(control.get_mut(), "{response}\r\n").unwrap();
                socket.write_all(contents.as_bytes()).unwrap();
                drop(socket);
                if command.starts_with("STOU") {
                    write!(control.get_mut(), "{end}\r\n").unwrap();
                    if !expect_listing {
                        break;
                    }
                } else {
                    control.get_mut().write_all(b"226 OK\r\n").unwrap();
                }
            }
        });
        let mut client = Client {
            control: BufReader::new(Stream::Plain(socket(peer).unwrap())),
            peer,
            tls: None,
            legacy: None,
            mlst_disabled: false,
            mfmt: None,
            discard: false,
            directory: None,
        };
        let url =
            RemoteUrl::from_path(std::path::Path::new("ftp://example.org/docs/draft.txt")).unwrap();
        let actual = client.create_empty(&url).unwrap();
        server.join().unwrap();
        assert_eq!(actual.as_deref(), expected);
    }

    #[test]
    fn unique_store_does_not_adopt_a_concurrent_writers_file() {
        unique_store_reply("150 FILE: draft.txt.1", "226 OK", Some("draft.txt.1"));
        unique_store_reply(
            "150 Opening",
            "226 Transfer complete (unique file name: draft.txt.1)",
            Some("draft.txt.1"),
        );
    }

    #[test]
    fn successful_store_without_a_reliable_name_never_replays_or_guesses() {
        for (start, end) in [
            ("150 Opening", "226 OK"),
            ("150 FILE: draft.txt.1", "226 FILE: draft.txt.2"),
            ("150 FILE: ../draft.txt", "226 OK"),
        ] {
            unique_store_reply(start, end, None);
        }
    }

    #[test]
    fn stou_only_accepts_a_confirmed_name_in_the_expected_directory() {
        let url =
            RemoteUrl::from_path(std::path::Path::new("ftp://example.org/docs/draft.txt")).unwrap();
        assert_eq!(
            unique_leaf(&url, "150 FILE: /docs/draft.txt.1\r\n"),
            Some("draft.txt.1")
        );
        assert_eq!(
            unique_leaf(&url, "125 FILE: draft.txt.2"),
            Some("draft.txt.2")
        );
        assert_eq!(
            unique_leaf(
                &url,
                "226 Transfer complete (unique file name: draft.txt.3)"
            ),
            Some("draft.txt.3")
        );
        assert_eq!(
            unique_leaf(&url, "250 File: \"/docs/draft.txt.4\""),
            Some("draft.txt.4")
        );
        for reply in [
            "150 FILE: /else/draft.txt",
            "150 FILE: ../draft.txt",
            "150 FILE: other",
            "150 OK",
            "150 FILE: draft.txt\\bad",
        ] {
            assert_eq!(unique_leaf(&url, reply), None);
        }
    }

    #[test]
    fn parses_single_item_facts_and_consumes_the_entire_reply() {
        let mut reader =
            &b"250-Listing\r\n type=file;size=23; /a/b c.txt\r\n250 End\r\n200 Next\r\n"[..];
        let info = reply(&mut reader).unwrap();
        assert_eq!(info.0, 250);
        assert_eq!(listing::mlst(&info.1, "b c.txt").unwrap().size, 23);
        assert!(listing::mlst(&info.1, "other.txt").is_none());
        assert_eq!(reply(&mut reader).unwrap().0, 200);
    }

    #[test]
    fn cache_respects_parent_case_and_expiry() {
        let entry = Entry::new("a", EntryKind::File, 12, None, 0);
        let mut cache = Directory {
            path: "/d".into(),
            read: Instant::now(),
            entries: [(std::sync::Arc::clone(&entry.name), entry)].into(),
        };
        assert_eq!(cache.lookup("/d", "a").unwrap().size, 12);
        assert!(cache.lookup("/D", "a").is_none());
        assert!(cache.lookup("/d", "A").is_none());
        cache.read -= Duration::from_secs(3);
        assert!(cache.lookup("/d", "a").is_none());
    }
}

#[cfg(test)]
mod streamed_listing_tests {
    use super::*;

    #[test]
    fn names_across_chunks_and_oversized_lines() {
        let mut legacy = None;
        let rows = stream_listing(
            BufReader::with_capacity(2, "type=file;size=1; 测试\r\ntype=dir; sub".as_bytes()),
            true,
            &mut legacy,
        )
        .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(&*rows[0].name, "测试");
        assert!(legacy.is_none());
        assert!(matches!(
            stream_listing(
                &vec![b'A'; MAX_LIST_LINE as usize + 1][..],
                true,
                &mut legacy
            ),
            Err(Error::TooLarge)
        ));
    }
}
