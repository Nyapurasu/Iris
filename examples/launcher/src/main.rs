//! A sandboxed launcher that uses Arke's generic popup and desktop services.

mod phonetic;
mod search;

use iris_plugin_api::{
    self as api,
    popup::{Application, Options, Row, Target},
    process as wire,
};
use rust_i18n::t;
use search::{Hit, Mode, Preferences, Saved, Search};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    io::{self, Read, Write},
};

rust_i18n::i18n!("locales", fallback = "en");

const PAGE: usize = 32;
const SEARCH_LIMIT: usize = 1024;

#[derive(Deserialize)]
struct Init {
    request_id_base: u64,
    settings: BTreeMap<String, Value>,
    preferences: Value,
}

#[derive(Deserialize)]
struct Command {
    id: String,
    ui_invocation: Option<u64>,
}

#[derive(Deserialize)]
struct Event {
    kind: String,
    #[serde(default)]
    view_id: u64,
    #[serde(default)]
    revision: u64,
    #[serde(default)]
    query: String,
    row: Option<u32>,
}

#[derive(Deserialize)]
struct FileResults {
    status: String,
    #[serde(default)]
    exact: Vec<Hit>,
    similar: Option<Vec<Hit>>,
    #[serde(default)]
    may_have_more: bool,
}

enum Pending {
    Open(Mode),
    Apps,
    Files { view: u64, revision: u64 },
    Saved,
}

struct View {
    id: u64,
    mode: Mode,
    revision: u64,
    query: String,
    hits: Vec<Hit>,
    index: String,
    candidate_limit: usize,
    fetch_more: bool,
    rows: Vec<Row>,
    keys: HashMap<String, u32>,
    sent: usize,
}

struct Launcher {
    preferences: Preferences,
    saved: Saved,
    saved_changed: bool,
    counter: u64,
    pending: HashMap<u64, Pending>,
    apps: Vec<Application>,
    phonetic: phonetic::Cache,
    view: Option<View>,
}

fn main() -> io::Result<()> {
    run(io::stdin().lock(), io::stdout().lock())
}

fn run(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    let version = wire::VERSION.to_le_bytes();
    if wire::read_frame(&mut input, wire::MAX_EVENT)? != (wire::HELLO, version.to_vec()) {
        return Err(invalid("unexpected launcher handshake"));
    }
    wire::write_frame(&mut output, wire::READY, &version, wire::MAX_REPLY)?;
    let mut launcher = None;
    loop {
        let (tag, bytes) = wire::read_frame(&mut input, wire::MAX_EVENT)?;
        let (code, body) = bytes
            .split_first_chunk::<4>()
            .ok_or_else(|| invalid("missing event code"))?;
        if tag != wire::EVENT {
            return Err(invalid("expected an Arke event"));
        }
        let mut peer = Peer {
            input: &mut input,
            output: &mut output,
        };
        let code = u32::from_le_bytes(*code);
        if code == api::INIT {
            let init = serde_json::from_slice(body)?;
            let mut state = Launcher::new(init);
            state.request(json!({"op": "get_state"}), Some(Pending::Saved), &mut peer)?;
            launcher = Some(state);
        } else if let Some(state) = &mut launcher {
            state.event(code, body, &mut peer)?;
        }
        wire::write_frame(
            &mut output,
            wire::DONE,
            &api::OK.to_le_bytes(),
            wire::MAX_REPLY,
        )?;
        if code == api::SHUTDOWN {
            return Ok(());
        }
    }
}

struct Peer<'a, R, W> {
    input: &'a mut R,
    output: &'a mut W,
}

impl<R: Read, W: Write> Peer<'_, R, W> {
    fn request(&mut self, body: &Value) -> io::Result<bool> {
        let bytes = serde_json::to_vec(body)?;
        if bytes.len() > api::MAX_REQUEST_BYTES {
            return Err(invalid("launcher request exceeds the host limit"));
        }
        wire::write_frame(&mut *self.output, wire::REQUEST, &bytes, wire::MAX_REPLY)?;
        let (tag, status) = wire::read_frame(&mut *self.input, wire::MAX_EVENT)?;
        let code = status.try_into().ok().map(i32::from_le_bytes);
        if tag != wire::REQUEST_STATUS {
            return Err(invalid("invalid launcher request acknowledgement"));
        }
        match code {
            Some(api::OK) => Ok(true),
            Some(api::BUSY | api::INVALID) => Ok(false),
            _ => Err(invalid("unknown launcher request status")),
        }
    }
}

impl Launcher {
    fn new(init: Init) -> Self {
        if let Some(locale) = init.preferences["language"].as_str() {
            rust_i18n::set_locale(locale);
        }
        Self {
            preferences: Preferences(init.settings),
            saved: Saved::default(),
            saved_changed: false,
            counter: init.request_id_base,
            pending: HashMap::new(),
            apps: Vec::new(),
            phonetic: phonetic::Cache::default(),
            view: None,
        }
    }

    fn request(
        &mut self,
        mut body: Value,
        pending: Option<Pending>,
        peer: &mut Peer<'_, impl Read, impl Write>,
    ) -> io::Result<bool> {
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or_else(|| invalid("launcher request ID overflow"))?;
        body["id"] = self.counter.into();
        let accepted = peer.request(&body)?;
        if accepted && let Some(pending) = pending {
            self.pending.insert(self.counter, pending);
        }
        Ok(accepted)
    }

    fn event(
        &mut self,
        code: u32,
        bytes: &[u8],
        peer: &mut Peer<'_, impl Read, impl Write>,
    ) -> io::Result<()> {
        match code {
            api::COMMAND => self.command(serde_json::from_slice(bytes)?, peer)?,
            api::RESPONSE => self.response(serde_json::from_slice(bytes)?, peer)?,
            api::POPUP_EVENT => self.popup_event(serde_json::from_slice(bytes)?, peer)?,
            api::SETTINGS_CHANGED => {
                let change: Value = serde_json::from_slice(bytes)?;
                if let Some(id) = change["id"].as_str() {
                    self.preferences
                        .0
                        .insert(id.into(), change["value"].clone());
                    if id == "enabled"
                        && change["value"].as_bool() == Some(false)
                        && let Some(view) = &self.view
                    {
                        self.request(json!({"op": "close_popup", "view_id": view.id}), None, peer)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn options(&self, mode: Mode) -> Options {
        let prefs = &self.preferences;
        let title = match mode {
            Mode::Search => t!("launcher.title"),
            Mode::ExcludeApps => t!("launcher.pick_app"),
            Mode::Restore => t!("launcher.exclusions"),
        };
        let monitor = prefs.value("monitor", "current");
        Options {
            title: title.into_owned(),
            placeholder: match mode {
                Mode::Search => t!("launcher.prompt"),
                Mode::ExcludeApps => t!("launcher.pick_app"),
                Mode::Restore => t!("launcher.exclusions"),
            }
            .into_owned(),
            visible_rows: prefs.number("visible_rows", 8),
            size: prefs.number("size", 0),
            position: prefs.number("position", 0),
            primary: monitor == "primary",
            display: (!matches!(monitor, "current" | "primary")).then(|| monitor.to_owned()),
            preview: prefs.flag("preview", true),
            clock: if mode == Mode::Search {
                prefs.number("clock", 1)
            } else {
                0
            },
            english_input: prefs.flag("english_input", false),
            follow_material: prefs.flag("follow_material", true),
            show_empty: mode != Mode::Search,
            selection_only: mode != Mode::Search,
        }
    }

    fn command(
        &mut self,
        command: Command,
        peer: &mut Peer<'_, impl Read, impl Write>,
    ) -> io::Result<()> {
        let mode = match command.id.as_str() {
            "toggle" if self.preferences.flag("enabled", true) => Mode::Search,
            "exclude_apps" => Mode::ExcludeApps,
            "restore" => Mode::Restore,
            "index_settings" => {
                self.request(json!({"op": "open_search_settings"}), None, peer)?;
                return Ok(());
            }
            "clear_history" => {
                self.saved.history.clear();
                return self.save(peer);
            }
            _ => return Ok(()),
        };
        if let Some(invocation) = command.ui_invocation {
            let options = self.options(mode);
            let toggle =
                mode == Mode::Search && self.view.as_ref().is_none_or(|view| view.mode == mode);
            self.request(json!({"op": "open_popup", "invocation": invocation, "options": options, "toggle": toggle}), Some(Pending::Open(mode)), peer)?;
        }
        Ok(())
    }

    fn response(
        &mut self,
        reply: Value,
        peer: &mut Peer<'_, impl Read, impl Write>,
    ) -> io::Result<()> {
        let Some(pending) = reply["id"].as_u64().and_then(|id| self.pending.remove(&id)) else {
            return Ok(());
        };
        if reply.get("error").is_some() {
            return Ok(());
        }
        let data = reply["result"].clone();
        match pending {
            Pending::Open(mode) => {
                let opened = data["view_id"].as_u64();
                if opened.is_some() && self.view.as_ref().map(|view| view.id) == opened {
                    return Ok(());
                }
                self.view = opened.map(|id| View::new(id, mode));
                if self.view.is_some() {
                    if mode == Mode::ExcludeApps
                        || (mode == Mode::Search && self.preferences.flag("apps", true))
                    {
                        self.request(json!({"op": "applications"}), Some(Pending::Apps), peer)?;
                    }
                    self.results(peer)?;
                }
            }
            Pending::Apps => {
                self.apps =
                    serde_json::from_value(data["applications"].clone()).unwrap_or_default();
                self.results(peer)?;
            }
            Pending::Files {
                view: owner,
                revision,
            } => {
                if let Some(view) = &mut self.view
                    && owner == view.id
                    && revision == view.revision
                {
                    let results: FileResults = serde_json::from_value(data)?;
                    view.index = results.status;
                    view.hits = results.exact;
                    view.hits.extend(results.similar.into_iter().flatten());
                    view.fetch_more = results.may_have_more && view.candidate_limit < SEARCH_LIMIT;
                    self.results(peer)?;
                    if self.view.as_ref().is_some_and(|view| {
                        view.fetch_more
                            && view.rows.len() < self.preferences.number("visible_rows", 8)
                    }) {
                        self.expand_search(peer)?;
                    }
                }
            }
            Pending::Saved => {
                if !self.saved_changed {
                    self.saved = serde_json::from_value(data).unwrap_or_default();
                    self.results(peer)?;
                }
            }
        }
        Ok(())
    }

    fn popup_event(
        &mut self,
        event: Event,
        peer: &mut Peer<'_, impl Read, impl Write>,
    ) -> io::Result<()> {
        if event.kind == "closed" {
            if self
                .view
                .as_ref()
                .is_some_and(|view| event.view_id == view.id)
            {
                self.view = None;
            }
            return Ok(());
        }
        let Some(view) = &mut self.view else {
            return Ok(());
        };
        if view.id != event.view_id {
            return Ok(());
        }
        if event.kind == "query" {
            view.query = event.query;
            view.revision = event.revision;
            view.hits.clear();
            view.keys.clear();
            view.candidate_limit = 64;
            view.fetch_more = false;
            view.index.clear();
            self.results(peer)?;
            return self.files(peer);
        }
        if view.revision != event.revision {
            return Ok(());
        }
        match event.kind.as_str() {
            "more" if view.sent < view.rows.len() => self.page(true, peer),
            "more" if view.fetch_more => self.expand_search(peer),
            "index_changed" => self.files(peer),
            "activate" | "exclude" => self.activate(&event, peer),
            _ => Ok(()),
        }
    }

    fn files(&mut self, peer: &mut Peer<'_, impl Read, impl Write>) -> io::Result<()> {
        if let Some(view) = &self.view
            && view.mode == Mode::Search
            && self.preferences.flag("files", true)
            && !view.query.trim().is_empty()
        {
            let revision = view.revision;
            let owner = view.id;
            self.pending
                .retain(|_, request| !matches!(request, Pending::Files { .. }));
            self.request(
                json!({"op": "search", "query": view.query, "limit": view.candidate_limit,
                "replace_pending": true, "use_history": false}),
                Some(Pending::Files {
                    view: owner,
                    revision,
                }),
                peer,
            )?;
        }
        Ok(())
    }

    fn expand_search(&mut self, peer: &mut Peer<'_, impl Read, impl Write>) -> io::Result<()> {
        if let Some(view) = &mut self.view {
            view.candidate_limit = (view.candidate_limit * 2).min(SEARCH_LIMIT);
            view.fetch_more = false;
        }
        self.files(peer)
    }

    fn activate(
        &mut self,
        event: &Event,
        peer: &mut Peer<'_, impl Read, impl Write>,
    ) -> io::Result<()> {
        let Some(view) = &self.view else {
            return Ok(());
        };
        let Some(row) = view.rows.iter().find(|row| Some(row.id) == event.row) else {
            return Ok(());
        };
        if view.mode == Mode::Restore {
            self.saved.excluded.retain(|item| item.target != row.target);
            self.save(peer)?;
            self.results(peer)?;
        } else if view.mode == Mode::ExcludeApps || event.kind == "exclude" {
            self.saved.exclude(row);
            self.save(peer)?;
            self.results(peer)?;
        } else if row.target == Target::Callback {
            self.request(json!({"op": "index_enable"}), None, peer)?;
        } else if self.preferences.flag("frequent", true) {
            self.saved.remember(row, &view.query);
            self.save(peer)?;
        }
        Ok(())
    }

    fn results(&mut self, peer: &mut Peer<'_, impl Read, impl Write>) -> io::Result<()> {
        let Some(view) = &mut self.view else {
            return Ok(());
        };
        view.rows = Search {
            mode: view.mode,
            preferences: &self.preferences,
            saved: &self.saved,
            apps: &self.apps,
            hits: &view.hits,
            query: &view.query,
            index_status: &view.index,
        }
        .rows(&mut self.phonetic);
        for row in &mut view.rows {
            let next = u32::try_from(view.keys.len()).unwrap_or_default();
            row.id = *view
                .keys
                .entry(search::identity(&row.target))
                .or_insert(next);
        }
        self.page(false, peer)
    }

    fn page(&mut self, append: bool, peer: &mut Peer<'_, impl Read, impl Write>) -> io::Result<()> {
        let Some(view) = &mut self.view else {
            return Ok(());
        };
        let start = if append { view.sent } else { 0 };
        let mut rows = Vec::new();
        let mut size = 0;
        for row in view.rows.iter().skip(start).take(PAGE) {
            let mut row = row.clone();
            if view.mode == Mode::Restore {
                row.target = Target::Callback;
            }
            size += serde_json::to_vec(&row)?.len() + 1;
            if size > 48 * 1024 {
                break;
            }
            rows.push(row);
        }
        view.sent = start + rows.len();
        let more = view.sent < view.rows.len() || view.fetch_more;
        let status = if view.index == "building" {
            t!("launcher.building")
        } else {
            "".into()
        };
        let payload = json!({"op": "update_popup", "view_id": view.id, "revision": view.revision, "append": append,
            "replace_pending": !append, "rows": rows, "has_more": more, "status": status});
        self.request(payload, None, peer)?;
        Ok(())
    }

    fn save(&mut self, peer: &mut Peer<'_, impl Read, impl Write>) -> io::Result<()> {
        self.saved_changed = true;
        let state = serde_json::to_value(&self.saved)?;
        if state.to_string().len() <= 48 * 1024 {
            self.request(json!({"op": "set_state", "state": state}), None, peer)?;
        }
        Ok(())
    }
}

impl View {
    fn new(id: u64, mode: Mode) -> Self {
        Self {
            id,
            mode,
            revision: 0,
            query: String::new(),
            hits: Vec::new(),
            index: String::new(),
            candidate_limit: 64,
            fetch_more: false,
            rows: Vec::new(),
            keys: HashMap::new(),
            sent: 0,
        }
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
