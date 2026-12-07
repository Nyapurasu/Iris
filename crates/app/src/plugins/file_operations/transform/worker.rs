//! Blocking I/O for one approved transform. Inputs and output paths are fixed by the host.

use crate::plugins::delivery::RequestId;
use std::io;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use iris_plugin_api::MAX_TRANSFORM_CHUNK;
use serde_json::{Value, json};

use super::{Command, Reply};
use crate::platform::plugins::{TransformDestination, TransformInput, TransformOutput};
use crate::plugins::file_operations::journal::{self, Owner, Record, Staged};

const IDLE: Duration = Duration::from_secs(30);
const LIFETIME: Duration = Duration::from_secs(600);
const BYTE_LIMIT: u64 = 64 * 1024 * 1024;
const MAX_OUTPUTS: u64 = 32;
const MAX_REQUESTS: usize = 8192;

pub(super) struct Init {
    pub session: u64,
    pub owner: Owner,
    pub epoch: u128,
    pub root: PathBuf,
    pub paths: Vec<PathBuf>,
    pub destination: PathBuf,
    pub cancelled: Arc<AtomicBool>,
}

struct Session {
    init: Init,
    inputs: Vec<TransformInput>,
    destination: TransformDestination,
    output: Option<Output>,
    output_count: u64,
    read_bytes: u64,
    written_bytes: u64,
}

struct Output {
    file: TransformOutput,
    operation_id: String,
    source: usize,
    length: u64,
}

pub(super) fn run(
    id: RequestId,
    init: Init,
    requests: &flume::Receiver<(RequestId, Command)>,
    replies: &flume::Sender<(RequestId, Vec<u8>)>,
) {
    let result = Session::open(init);
    let mut session = match result {
        Ok(session) => session,
        Err(error) => {
            log::debug!("Cannot open plugin transform: {error}");
            let _ = replies.send(Reply(id, Err("transform_input_unavailable")).encode());
            return;
        }
    };
    let sources: Vec<_> = session
        .init
        .paths
        .iter()
        .zip(&session.inputs)
        .map(|(path, input)| json!({"name": path.file_name().and_then(|name| name.to_str()), "size": input.size()}))
        .collect();
    if replies.send(Reply(id, Ok(json!({
        "session": session.init.session, "sources": sources,
        "max_chunk": MAX_TRANSFORM_CHUNK, "max_bytes": BYTE_LIMIT, "max_outputs": MAX_OUTPUTS,
    }))).encode()).is_err() {
        return;
    }
    let expires = Instant::now() + LIFETIME;
    for _ in 0..MAX_REQUESTS {
        let now = Instant::now();
        if now >= expires || session.cancelled() {
            break;
        }
        let Ok((id, command)) = requests.recv_deadline(expires.min(now + IDLE)) else {
            break;
        };
        if session.cancelled() {
            break;
        }
        let result = match command {
            Command::Read {
                source,
                offset,
                length,
            } => session.read(source, offset, length),
            Command::Output { source, name } => session.stage(source, &name),
            Command::Write {
                operation_id,
                offset,
                hex,
            } => session.write(&operation_id, offset, &hex),
            Command::Commit { operation_id, size } => session.commit(&operation_id, size),
            Command::Discard { operation_id } => session.discard(&operation_id),
        };
        if replies.send(Reply(id, result).encode()).is_err() {
            break;
        }
    }
}

impl Session {
    fn open(init: Init) -> io::Result<Self> {
        let mut inputs = Vec::with_capacity(init.paths.len());
        for path in &init.paths {
            check_cancelled(&init.cancelled)?;
            inputs.push(TransformInput::open(path)?);
        }
        check_cancelled(&init.cancelled)?;
        let destination = TransformDestination::open(init.destination.clone())?;
        Ok(Self {
            init,
            inputs,
            destination,
            output: None,
            output_count: 0,
            read_bytes: 0,
            written_bytes: 0,
        })
    }

    fn cancelled(&self) -> bool {
        self.init.cancelled.load(Ordering::Acquire)
    }

    fn read(&mut self, source: usize, offset: u64, length: usize) -> Result<Value, &'static str> {
        let input = self
            .inputs
            .get_mut(source)
            .ok_or("invalid_transform_source")?;
        if offset > input.size() || !(1..=MAX_TRANSFORM_CHUNK).contains(&length) {
            return Err("invalid_transform_chunk");
        }
        let count = (length as u64).min(input.size() - offset);
        if self.read_bytes + count > BYTE_LIMIT {
            return Err("transform_read_limit");
        }
        let bytes = input.read(offset, count as usize).map_err(|error| {
            log::debug!("Plugin transform source read failed: {error}");
            "transform_read_failed"
        })?;
        let next = offset + bytes.len() as u64;
        self.read_bytes += bytes.len() as u64;
        Ok(
            json!({"hex": iris_core::format::hex(&bytes), "offset": next, "eof": next == input.size()}),
        )
    }

    fn stage(&mut self, source: usize, name: &str) -> Result<Value, &'static str> {
        if self.output.is_some() {
            return Err("transform_output_pending");
        }
        if self.output_count >= MAX_OUTPUTS {
            return Err("transform_output_limit");
        }
        if source >= self.inputs.len() {
            return Err("invalid_transform_source");
        }
        if name.encode_utf16().count() > 255 || iris_core::path::validate_file_name(name).is_err() {
            return Err("invalid_transform_name");
        }
        let file = self.destination.stage(name).map_err(|error| {
            log::debug!("Cannot stage plugin transform output: {error}");
            "transform_stage_failed"
        })?;
        self.output_count += 1;
        let serial = (1_u64 << 63) | (self.init.session << 6) | self.output_count;
        let operation_id = journal::id(self.init.epoch, serial);
        self.output = Some(Output {
            file,
            operation_id: operation_id.clone(),
            source,
            length: 0,
        });
        Ok(json!({"operation_id": operation_id}))
    }

    fn write(&mut self, operation_id: &str, offset: u64, hex: &str) -> Result<Value, &'static str> {
        if hex.is_empty() || hex.len() > MAX_TRANSFORM_CHUNK * 2 {
            return Err("invalid_transform_chunk");
        }
        let bytes = iris_core::format::from_hex(hex).ok_or("invalid_transform_chunk")?;
        let output = self
            .output
            .as_mut()
            .filter(|output| output.operation_id == operation_id)
            .ok_or("invalid_transform_output")?;
        if output.length != offset {
            return Err("invalid_transform_offset");
        }
        if self.written_bytes + bytes.len() as u64 > BYTE_LIMIT {
            return Err("transform_write_limit");
        }
        self.written_bytes += bytes.len() as u64;
        if output.file.write(&bytes).is_err() {
            self.output.take();
            return Err("transform_write_failed");
        }
        output.length += bytes.len() as u64;
        Ok(json!({"offset": output.length}))
    }

    fn commit(&mut self, operation_id: &str, size: u64) -> Result<Value, &'static str> {
        let output = self
            .output
            .as_ref()
            .filter(|output| output.operation_id == operation_id)
            .ok_or("invalid_transform_output")?;
        if output.length != size {
            return Err("invalid_transform_size");
        }
        let output = self.output.take().ok_or("invalid_transform_output")?;
        publish(output, &self.init)
    }

    fn discard(&mut self, operation_id: &str) -> Result<Value, &'static str> {
        if self
            .output
            .as_ref()
            .is_none_or(|output| output.operation_id != operation_id)
        {
            return Err("invalid_transform_output");
        }
        self.output.take();
        Ok(json!({"discarded": true}))
    }
}

fn publish(output: Output, init: &Init) -> Result<Value, &'static str> {
    let source = &init.paths[output.source];
    let destination = output.file.target().to_owned();
    let token = output.operation_id;
    let mut record = Record {
        owner: init.owner.clone(),
        intent: vec![(source.clone(), destination.clone())],
        staged: Vec::new(),
        result: None,
    };
    let mut writer = journal::Writer::new(&init.root, &token).map_err(|error| {
        log::warn!("Cannot claim plugin export receipt: {error}");
        "transform_commit_failed"
    })?;
    let mut saved = false;
    let result = output.file.publish(|path, identity| {
        check_cancelled(&init.cancelled)?;
        record.staged.push(Staged {
            source: source.clone(),
            destination: destination.clone(),
            temporary: path.to_owned(),
            identity,
        });
        journal::save(&init.root, &token, &record, true)?;
        saved = true;
        check_cancelled(&init.cancelled)
    });
    let status = match &result {
        Ok(()) => "done",
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => "destination_exists",
        Err(error) if error.kind() == io::ErrorKind::Interrupted => "cancelled",
        Err(error) => {
            log::debug!("Plugin export publication failed: {error}");
            "failed"
        }
    };
    if !saved {
        return Err(if status == "cancelled" {
            "transform_cancelled"
        } else {
            "transform_commit_failed"
        });
    }
    let payload = json!({"status": status, "operation_id": token, "destination": destination, "size": output.length});
    record.result = Some(payload.clone());
    if let Err(error) = journal::save(&init.root, &token, &record, false) {
        log::warn!("Cannot finalize plugin export receipt: {error}");
        return Ok(json!({"operation_id": token, "status": "needs_reconciliation"}));
    }
    writer.settled();
    Ok(payload)
}

fn check_cancelled(cancelled: &AtomicBool) -> io::Result<()> {
    if cancelled.load(Ordering::Acquire) {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Ok(())
}
