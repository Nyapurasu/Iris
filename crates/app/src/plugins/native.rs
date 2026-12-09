//! Starts a sandbox only when a native plugin receives its first command.

use std::cell::RefCell;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use gpui::App;
use iris_plugin_api::{self as api, process as wire};
use serde_json::Value;

use super::{
    Host, Implementation, Installed,
    delivery::{Activity, Event, FollowUp, Lease, Outbox, RequestId},
    loading, mailbox, package,
};

const IDLE: Duration = Duration::from_secs(30);
const REPLY: Duration = Duration::from_secs(5);
const MAX_EVENTS: usize = 16;
pub(super) const MAX_PROCESSES: usize = 4;
static NEXT_SESSION: AtomicU32 = AtomicU32::new(1);

pub(super) struct Native {
    plugin: Installed,
    requests: mailbox::Sender,
    worker: RefCell<Option<Worker>>,
}

struct Worker {
    session: u32,
    resident: bool,
    alive: Arc<AtomicBool>,
    activity: Activity,
    events: Outbox,
    stop: flume::Sender<()>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        let _ = self.stop.try_send(());
    }
}

impl Native {
    pub(super) fn new(plugin: Installed, requests: mailbox::Sender) -> Self {
        Self {
            plugin,
            requests,
            worker: RefCell::new(None),
        }
    }

    pub(super) fn running(&self) -> bool {
        self.worker.borrow().is_some()
    }

    pub(super) fn hold(&self) -> Option<Lease> {
        self.worker
            .borrow()
            .as_ref()
            .map(|worker| worker.activity.hold())
    }

    pub(super) fn start(&self, cx: &mut App) -> Result<(), String> {
        if let Some(worker) = self.worker.borrow().as_ref() {
            return worker
                .alive
                .load(Ordering::Acquire)
                .then_some(())
                .ok_or_else(|| "plugin is stopping".into());
        }
        let session = NEXT_SESSION
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|last| format!("plugin session counter exhausted at {last}"))?;
        let plugin = self.plugin.clone();
        let id = plugin.manifest.id.clone();
        let cache = crate::paths::local_dir()
            .ok_or("plugin runtime directory unavailable")?
            .join("plugin-runtime-v1");
        let resident = self.resident(cx);
        let mut init = loading::init_payload(&plugin, cx)?;
        init["request_id_base"] = Value::from(u64::from(session) << 32);
        let alive = Arc::new(AtomicBool::new(true));
        let (stop, stopped) = flume::bounded(1);
        let (done, completed) = flume::bounded(1);
        let requests = self.requests.with_session(session, Arc::clone(&alive));
        let (events, pending) = Outbox::new(requests.clone());
        let state = Arc::clone(&alive);
        let activity = Activity::default();
        let idle = (!resident).then(|| Idle {
            timeout: IDLE,
            activity: activity.clone(),
        });
        thread::Builder::new()
            .name("plugin-host".into())
            .spawn(move || {
                let mut restored = false;
                let result = run(
                    &plugin,
                    &cache,
                    init,
                    &requests,
                    (&pending, &stopped),
                    idle,
                    |ready| {
                        if state.load(Ordering::Acquire) {
                            restored = package::record_trial(&plugin, ready);
                        }
                    },
                );
                state.store(false, Ordering::Release);
                let _ = done.send((result.map_err(|error| error.to_string()), restored));
            })
            .map_err(|error| error.to_string())?;
        self.worker.replace(Some(Worker {
            session,
            resident,
            alive,
            activity,
            events,
            stop,
        }));
        cx.spawn(async move |cx| {
            let (result, restored) = completed
                .recv_async()
                .await
                .unwrap_or_else(|_| (Err("plugin supervisor stopped".into()), false));
            cx.update(|cx| finished(&id, session, result, restored, cx));
        })
        .detach();
        Ok(())
    }

    pub(super) fn stop(&self) {
        if let Some(worker) = self.worker.borrow().as_ref() {
            worker.alive.store(false, Ordering::Release);
            let _ = worker.stop.try_send(());
        }
    }

    fn resident(&self, cx: &App) -> bool {
        super::keep_running(&self.plugin, cx)
    }

    pub(super) fn sync(&self, cx: &mut App) {
        let id = &self.plugin.manifest.id;
        let resident = self.resident(cx);
        let running = self.worker.borrow().as_ref().map(|worker| worker.resident);
        let active = super::permissions::active(id, cx);
        if !active || running.is_some_and(|running| resident != running) {
            self.stop();
        } else if resident
            && running.is_none()
            && !cx.global::<Host>().failures.contains_key(id)
            && super::native_count(cx) < MAX_PROCESSES
            && let Err(error) = self.start(cx)
        {
            cx.global_mut::<Host>().failures.insert(id.clone(), error);
        }
    }

    pub(super) fn send(&self, code: u32, bytes: &[u8]) -> i32 {
        let worker = self.worker.borrow();
        let Some(worker) = worker
            .as_ref()
            .filter(|worker| worker.alive.load(Ordering::Acquire))
        else {
            return api::INVALID;
        };
        worker.events.send(code, bytes, 0, FollowUp::None)
    }

    pub(super) fn reply(&self, id: RequestId, code: u32, bytes: &[u8]) -> i32 {
        self.worker
            .borrow()
            .as_ref()
            .map_or(api::INVALID, |worker| {
                worker.events.reply(id, code, bytes, 0, FollowUp::None)
            })
    }
}

fn finished(id: &str, session: u32, result: Result<(), String>, restored: bool, cx: &mut App) {
    let Some(plugin) = cx
        .try_global::<Host>()
        .and_then(|host| host.loaded.get(id))
        .cloned()
    else {
        return;
    };
    let Implementation::Native(native) = &plugin.implementation else {
        return;
    };
    if native
        .worker
        .borrow()
        .as_ref()
        .is_none_or(|worker| worker.session != session)
    {
        return;
    }
    native.worker.take();
    super::session_finished(id, plugin, result, restored, cx);
}

type Frame = (u8, Vec<u8>);

struct Peer<'a> {
    send: flume::Sender<Frame>,
    receive: flume::Receiver<io::Result<Frame>>,
    stop: &'a flume::Receiver<()>,
}

impl Peer<'_> {
    fn write(&self, tag: u8, body: Vec<u8>) -> io::Result<()> {
        self.send
            .try_send((tag, body))
            .map_err(|error| io::Error::new(io::ErrorKind::BrokenPipe, error.to_string()))
    }

    fn read(&self, until: Instant) -> io::Result<Frame> {
        flume::Selector::new()
            .recv(self.stop, |_| Err(io::ErrorKind::Interrupted.into()))
            .recv(&self.receive, |frame| {
                frame.map_err(|error| io::Error::new(io::ErrorKind::UnexpectedEof, error))?
            })
            .wait_deadline(until)
            .map_err(|error| io::Error::new(io::ErrorKind::TimedOut, error))?
    }

    fn event(&self, event: Event, requests: &mailbox::Sender) -> io::Result<()> {
        let mut data = event.code.to_le_bytes().to_vec();
        data.extend_from_slice(&event.body);
        self.write(wire::EVENT, data)?;
        let expires = Instant::now() + REPLY;
        let mut count = 0;
        loop {
            match self.read(expires)? {
                (wire::DONE, data) if data == api::OK.to_le_bytes() => return Ok(()),
                (wire::DONE, data) => {
                    let status = data.try_into().ok().map(i32::from_le_bytes);
                    return Err(broken(&format!("plugin rejected the event ({status:?})")));
                }
                (wire::REQUEST, data) if count < MAX_EVENTS => {
                    count += 1;
                    let status = requests.submit(&data);
                    self.write(wire::REQUEST_STATUS, status.to_le_bytes().to_vec())?;
                }
                _ => return Err(broken("invalid plugin event reply")),
            }
        }
    }

    fn initialize(&self, init: Value, requests: &mailbox::Sender) -> io::Result<()> {
        let version = wire::VERSION.to_le_bytes();
        self.write(wire::HELLO, version.to_vec())?;
        let (tag, data) = self.read(Instant::now() + REPLY)?;
        if tag != wire::READY || data != version {
            return Err(broken("plugin protocol handshake failed"));
        }
        self.event(
            Event::control(api::INIT, serde_json::to_vec(&init)?),
            requests,
        )
    }
}

fn broken(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

struct Idle {
    timeout: Duration,
    activity: Activity,
}

fn run(
    plugin: &Installed,
    cache: &Path,
    init: Value,
    requests: &mailbox::Sender,
    (events, stop): (&flume::Receiver<Event>, &flume::Receiver<()>),
    idle: Option<Idle>,
    on_start: impl FnOnce(bool),
) -> io::Result<()> {
    let image = package::runtime_image::prepare(cache, plugin)?;
    if !matches!(stop.try_recv(), Err(flume::TryRecvError::Empty)) {
        return Ok(());
    }
    let sessions = cache
        .parent()
        .ok_or_else(|| broken("missing plugin data directory"))?
        .join("plugin-sessions");
    std::fs::create_dir_all(&sessions)?;
    let directory = tempfile::Builder::new()
        .prefix("arkeplugin")
        .tempdir_in(&sessions)?;
    let name = directory
        .path()
        .file_name()
        .ok_or_else(|| broken("invalid sandbox path"))?;
    let profile = format!(
        "{}{}",
        super::profile_prefix(
            sessions
                .parent()
                .ok_or_else(|| broken("invalid sessions path"))?
        ),
        name.to_string_lossy()
    );
    let (_process, input, mut output) =
        crate::platform::plugins::spawn_plugin(&image, directory.path(), &profile)?;
    let (send, outgoing) = flume::bounded::<Frame>(2);
    let (incoming, receive) = flume::bounded(2);
    thread::Builder::new()
        .name("plugin-read".into())
        .spawn(move || {
            loop {
                let frame = wire::read_frame(&mut output, wire::MAX_REPLY);
                let failed = frame.is_err();
                if incoming.send(frame).is_err() || failed {
                    break;
                }
            }
        })?;
    thread::Builder::new()
        .name("plugin-write".into())
        .spawn(move || {
            let mut input = io::BufWriter::new(input);
            while let Ok((tag, body)) = outgoing.recv() {
                if wire::write_frame(&mut input, tag, &body, wire::MAX_EVENT).is_err() {
                    break;
                }
            }
        })?;
    let peer = Peer {
        send,
        receive,
        stop,
    };
    let started = peer.initialize(init, requests);
    if !matches!(&started, Err(error) if error.kind() == io::ErrorKind::Interrupted) {
        on_start(started.is_ok());
    }
    match started.and_then(|()| serve(&peer, requests, events, idle)) {
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(()),
        result => result,
    }
}

fn serve(
    peer: &Peer<'_>,
    requests: &mailbox::Sender,
    events: &flume::Receiver<Event>,
    idle: Option<Idle>,
) -> io::Result<()> {
    loop {
        let selection = flume::Selector::new()
            .recv(peer.stop, |_| Ok(None))
            .recv(events, |event| Ok(event.ok()))
            .recv(&peer.receive, |_| {
                Err(broken("plugin exited or sent an unsolicited frame"))
            });
        let next = if let Some(idle) = &idle {
            selection.wait_timeout(idle.timeout)
        } else {
            Ok(selection.wait())
        };
        match next {
            Ok(Ok(Some(event))) => peer.event(event, requests)?,
            Ok(Ok(None)) => return Ok(()),
            Ok(Err(error)) => return Err(error),
            Err(_) if idle.as_ref().is_some_and(|idle| idle.activity.busy()) => {}
            Err(_) => {
                let _ = peer.event(Event::control(api::SHUTDOWN, b"null".to_vec()), requests);
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    /// The fixture is compiled separately with the Windows SDK for an opt-in OS-boundary check.
    #[test]
    #[ignore = "requires ARKE_PLUGIN_SANDBOX_FIXTURE and a real non-elevated Windows desktop"]
    fn native_process_isolated_handshake_idle_crash_and_timeout() {
        let fixture = std::env::var_os("ARKE_PLUGIN_SANDBOX_FIXTURE").unwrap();
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source");
        let catalog = directory.path().join("installed");
        std::fs::create_dir(&source).unwrap();
        let id = "org.arke.process-test";
        let manifest = serde_json::json!({
            "id": id,
            "name": "Native process fixture",
            "version": "1.0.0",
            "runtime": "native",
            "architecture": std::env::consts::ARCH,
            "api_version": wire::VERSION,
            "library": "test.exe",
        });
        std::fs::write(source.join("plugin.json"), manifest.to_string()).unwrap();
        std::fs::copy(fixture, source.join("test.exe")).unwrap();
        package::install(&catalog, &source).unwrap();
        let plugin = package::inspect(&catalog.join(id), id).unwrap();
        let secret = directory.path().join("private.txt");
        std::fs::write(&secret, "private").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let init = serde_json::json!({
            "probe_path": secret.to_string_lossy().replace('\\', "/"),
            "probe_port": listener.local_addr().unwrap().port(),
        });
        let base = 7_u64 << 32;
        let inbox = mailbox::Inbox::new();
        let requests = inbox
            .sender(id.into())
            .with_session(7, Arc::new(AtomicBool::new(true)));
        let mut startup_times = Vec::new();
        for action in ["read", "read", "crash", "hang"] {
            let (events, receive) = flume::bounded(1);
            let (_stop, stopped) = flume::bounded(1);
            events
                .send(Event::control(
                    api::COMMAND,
                    serde_json::to_vec(&serde_json::json!({ "action": action, "base": base }))
                        .unwrap(),
                ))
                .unwrap();
            let started = Instant::now();
            let result = run(
                &plugin,
                &directory.path().join("images"),
                init.clone(),
                &requests,
                (&receive, &stopped),
                Some(Idle {
                    timeout: Duration::from_millis(150),
                    activity: Activity::default(),
                }),
                |ready| {
                    if ready {
                        startup_times.push(started.elapsed());
                    }
                },
            );
            match action {
                "read" => {
                    result.unwrap();
                    assert_eq!(inbox.pop().unwrap().plugin, id);
                    assert_eq!(
                        listener.accept().unwrap_err().kind(),
                        io::ErrorKind::WouldBlock
                    );
                }
                "crash" => assert!(result.is_err()),
                _ => assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut),
            }
        }
        assert_eq!(startup_times.len(), 4);
        writeln!(
            io::stderr().lock(),
            "Native fixture start and handshake: cold {:.2?}, warm {:.2?}",
            startup_times[0],
            startup_times[1]
        )
        .unwrap();
        drop(listener);
    }
}
