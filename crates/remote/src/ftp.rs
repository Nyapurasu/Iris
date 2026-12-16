//! Passive FTP and explicit FTPS. One control connection per operation, reused when idle.
//! A failed or interrupted transfer discards its control stream (a final reply may be pending).

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use iris_core::remote::{RemoteUrl, Scheme};
use iris_core::{Entry, EntryKind};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName};

use crate::{RemoteError as Error, RemoteResult as Result, TransferSink};

mod listing;

const TIMEOUT: Duration = Duration::from_secs(25);
const MAX_LIST: u64 = 32 * 1024 * 1024;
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
    legacy: bool,
    mlst_disabled: bool,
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
        legacy: bool,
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
        let mut addresses = (url.host.as_str(), url.port)
            .to_socket_addrs()
            .map_err(|_err| Error::NoSuchHost(url.host.clone()))?;
        let tcp = addresses
            .find_map(|a| socket(a).ok())
            .ok_or_else(|| Error::Unreachable(url.host.clone()))?;
        let mut client = Self {
            peer: tcp.peer_addr()?,
            control: BufReader::new(Stream::Plain(tcp)),
            tls: None,
            legacy,
            mlst_disabled: false,
            directory: None,
        };
        let greeting = reply(&mut client.control)?;
        if greeting.0 == 120 {
            reply(&mut client.control)?.expect(&[220])?;
        } else {
            greeting.expect(&[220])?;
        }
        if url.scheme == Scheme::Ftps {
            client.command("AUTH TLS")?.expect(&[234])?;
            let tls = Tls::new(&url.host)?;
            let Stream::Plain(tcp) = client.control.into_inner() else {
                return Err(invalid());
            };
            client.control = BufReader::new(tls.wrap(tcp)?);
            client.tls = Some(tls);
        }
        let login = client.command(&format!("USER {user}"))?;
        if login.0 == 331 {
            client
                .command(&format!("PASS {password}"))?
                .expect(&[230, 202])?;
        } else {
            login.expect(&[230])?;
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
        if self.legacy && !line.starts_with("PASS ") && !line.starts_with("USER ") {
            let (bytes, _, failed) = encoding_rs::GBK.encode(line);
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

    pub(crate) fn legacy(&self) -> bool {
        self.legacy
    }

    fn start(&mut self, cmd: &str) -> Result<Option<Stream>> {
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
            None => Ok(Some(Stream::Plain(tcp))),
            Some(tls) => tls.wrap(tcp).map(Some),
        }
    }

    fn finish(&mut self, mut stream: Stream) -> Result<()> {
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
        reply(&mut self.control)?.expect(&[226, 250])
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
        let modern = self.start(&format!("MLSD {}", url.path))?;
        let mlsd = modern.is_some();
        let mut data = match modern {
            Some(data) => data,
            None => self
                .start(&format!("LIST {}", url.path))?
                .ok_or_else(invalid)?,
        };
        let mut bytes = Vec::new();
        Read::by_ref(&mut data)
            .take(MAX_LIST + 1)
            .read_to_end(&mut bytes)
            .map_err(network)?;
        if bytes.len() as u64 > MAX_LIST {
            return Err(Error::TooLarge);
        }
        self.finish(data)?;
        if !self.legacy
            && let Ok(text) = std::str::from_utf8(&bytes)
        {
            return listing::parse(text, mlsd);
        }
        let text = encoding_rs::GBK
            .decode_without_bom_handling_and_without_replacement(&bytes)
            .ok_or_else(invalid)?;
        self.legacy = true;
        listing::parse(&text, mlsd)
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
        if !self.mlst_disabled && !self.legacy {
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

#[cfg(test)]
mod tests {
    use super::*;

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
