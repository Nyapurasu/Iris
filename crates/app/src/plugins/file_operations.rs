//! Host-managed file operations limited to the selection of one explicit command.

use crate::plugins::delivery::RequestId;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use gpui::{AnyWindowHandle, App, WeakEntity, WindowId};
use parking_lot::Mutex;
use rust_i18n::t;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    Host,
    context_menu::Invocation,
    limits::{Budget, Permit},
    permissions::{self, Permission},
    services::{respond, respond_error},
};
use crate::explorer::Explorer;
use crate::platform::types::{FileItemOutcome, FileItemResult};
use crate::shell::{FileOp, OpOutcome, ShellError};
use crate::workspace::Workspace;

pub(super) mod journal;
mod staged_copy;
pub(super) mod transform;

const INVOCATION_LIFETIME: Duration = Duration::from_secs(10);
const MAX_BATCH: usize = 32;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Rename,
    Copy,
    Move,
    Transform,
}

impl Kind {
    pub(super) const fn permission(self) -> Permission {
        match self {
            Self::Rename => Permission::FileRename,
            Self::Copy => Permission::FileCopy,
            Self::Move => Permission::FileMove,
            Self::Transform => Permission::FileExport,
        }
    }

    pub(super) fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Rename => t!("menu.rename"),
            Self::Copy => t!("menu.copy_to_other_pane"),
            Self::Move => t!("menu.move_to_other_pane"),
            Self::Transform => t!("plugins.transform"),
        }
    }

    const fn needs_peer(self) -> bool {
        matches!(self, Self::Copy | Self::Move)
    }
}

pub(super) struct Invocations {
    enabled: bool,
    root: Option<PathBuf>,
    stage_local_copies: bool,
    #[cfg(test)]
    _test_directory: Option<tempfile::TempDir>,
    next: u64,
    pending: BTreeMap<String, Scope>,
    epoch: u128,
    active: BTreeMap<String, Weak<Receipt>>,
    commits: Budget,
    reads: Budget,
}

impl Default for Invocations {
    fn default() -> Self {
        let epoch = journal::epoch();
        // Keep numeric invocation IDs in the interoperable JSON integer range and
        // avoid immediately reissuing old IDs after the host restarts.
        let first = u64::try_from(epoch & ((1_u128 << 40) - 1)).unwrap_or_default() << 12;
        Self {
            enabled: false,
            root: None,
            stage_local_copies: false,
            #[cfg(test)]
            _test_directory: None,
            next: first,
            pending: BTreeMap::new(),
            epoch,
            active: BTreeMap::new(),
            commits: Budget::new(1, 2),
            reads: Budget::new(1, 2),
        }
    }
}

struct Scope {
    id: u64,
    kind: Kind,
    issued: Instant,
    owner: AnyWindowHandle,
    view: WeakEntity<Explorer>,
    sources: Vec<PathBuf>,
    batch: bool,
    destination: Option<PathBuf>,
}

impl Invocations {
    pub(super) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            stage_local_copies: true,
            root: crate::paths::local_dir().map(|base| base.join("plugin-write-journal-v1")),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(super) fn for_test() -> Self {
        let directory = tempfile::tempdir().unwrap();
        Self {
            enabled: true,
            root: Some(directory.path().to_owned()),
            _test_directory: Some(directory),
            ..Self::default()
        }
    }

    pub(super) fn journal_root(&self) -> Option<PathBuf> {
        self.root.clone()
    }

    pub(super) fn close(&mut self, window: WindowId) {
        self.pending
            .retain(|_, scope| scope.owner.window_id() != window);
        for receipt in self.active.values().filter_map(Weak::upgrade) {
            if receipt.window == window {
                receipt.revoked.store(true, Ordering::Release);
            }
        }
    }
}

pub(super) fn allowed(plugin: &str, kind: Kind, cx: &App) -> bool {
    cx.try_global::<Host>()
        .is_some_and(|host| host.file_operations.enabled)
        && permissions::allowed(plugin, Permission::Selection, cx)
        && permissions::allowed(plugin, kind.permission(), cx)
        && (kind != Kind::Transform || permissions::allowed(plugin, Permission::FileRead, cx))
}

pub(super) fn settings_changed(cx: &mut App) {
    let revoked: Vec<_> = cx
        .global::<Host>()
        .file_operations
        .pending
        .iter()
        .filter(|(plugin, scope)| !allowed(plugin, scope.kind, cx))
        .map(|(plugin, _)| plugin.clone())
        .collect();
    let pending = &mut cx.global_mut::<Host>().file_operations.pending;
    for plugin in revoked {
        pending.remove(&plugin);
    }
    for receipt in cx
        .global::<Host>()
        .file_operations
        .active
        .values()
        .filter_map(Weak::upgrade)
    {
        if !receipt.allowed(cx) {
            receipt.revoked.store(true, Ordering::Release);
        }
    }
}

pub(super) fn targets<'a>(
    kind: Kind,
    batch: bool,
    directory: Option<&Path>,
    selection: &'a [(PathBuf, bool)],
    peer: Option<&Path>,
) -> Option<&'a [(PathBuf, bool)]> {
    let directory = directory?;
    let limit = if batch { MAX_BATCH } else { 1 };
    if !(1..=limit).contains(&selection.len())
        || selection.iter().any(|(source, folder)| {
            *folder || !drive_path(source) || source.parent() != Some(directory)
        })
    {
        return None;
    }
    if kind.needs_peer() {
        let peer = peer.filter(|peer| drive_path(peer))?;
        if iris_core::path::same(directory, peer) {
            return None;
        }
    }
    Some(selection)
}

fn drive_path(path: &Path) -> bool {
    let mut components = path.components();
    path.is_absolute()
        && matches!(components.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
        && components.all(|component| match component {
            Component::RootDir => true,
            Component::Normal(name) => name
                .to_str()
                .is_some_and(|name| iris_core::path::validate_file_name(name).is_ok()),
            _ => false,
        })
}

pub(super) fn offer(
    plugin: &str,
    kind: Kind,
    batch: bool,
    invocation: &Invocation,
    cx: &mut App,
) -> Option<Value> {
    let view = invocation.view.upgrade()?;
    let workspace = invocation.owner.downcast::<Workspace>()?.read(cx).ok()?;
    let (explorer, peer) = workspace.plugin_file_panes(&view, cx)?;
    let selection = targets(
        kind,
        batch,
        invocation.directory.as_deref(),
        &invocation.selection,
        peer,
    )?;
    let sources: Vec<_> = selection.iter().map(|(path, _)| path.clone()).collect();
    if !explorer.plugin_files_selected(&sources) {
        return None;
    }
    let destination = peer.filter(|_| kind.needs_peer()).map(Path::to_path_buf);
    let invocations = &mut cx.global_mut::<Host>().file_operations;
    invocations.next = invocations.next.checked_add(1)?;
    let id = invocations.next;
    let operation_id = journal::id(invocations.epoch, id);
    let mut payload = json!({
        "invocation": id, "operation_id": operation_id, "kind": kind, "destination": destination
    });
    if batch {
        payload["batch"] = json!(true);
    }
    invocations.pending.insert(
        plugin.to_owned(),
        Scope {
            id,
            kind,
            issued: Instant::now(),
            owner: invocation.owner,
            view: invocation.view.clone(),
            sources,
            batch,
            destination,
        },
    );
    Some(payload)
}

pub(super) fn request(
    plugin: &str,
    id: RequestId,
    invocation: u64,
    operation_id: Option<String>,
    new_name: Option<String>,
    new_names: Option<Vec<String>>,
    cx: &mut App,
) {
    let invocations = &cx.global::<Host>().file_operations;
    let token = journal::id(invocations.epoch, invocation);
    if let Some(operation_id) = operation_id.as_ref().filter(|value| *value != &token) {
        status(plugin, id, operation_id.clone(), cx);
        return;
    }
    let pending = &invocations.pending;
    let Some(kind) = pending
        .get(plugin)
        .filter(|scope| scope.id == invocation && scope.kind != Kind::Transform)
        .map(|scope| scope.kind)
    else {
        status(plugin, id, operation_id.unwrap_or(token), cx);
        return;
    };
    if let Err(error) = begin_write(
        plugin,
        id.clone(),
        invocation,
        kind,
        RenameNames {
            single: new_name,
            batch: new_names,
        },
        cx,
    ) {
        respond_error(plugin, id, error, cx);
    }
}

struct RenameNames {
    single: Option<String>,
    batch: Option<Vec<String>>,
}

pub(super) fn apply_form_rename(
    plugin: &str,
    selection: &Invocation,
    names: Vec<String>,
    cx: &mut App,
) -> Result<(), &'static str> {
    let kind = Kind::Rename;
    if !allowed(plugin, kind, cx) {
        return Err("permission_denied");
    }
    let payload = offer(plugin, kind, true, selection, cx).ok_or("file_context_changed")?;
    let invocation = payload["invocation"]
        .as_u64()
        .ok_or("invalid_file_invocation")?;
    begin_write(
        plugin,
        RequestId::unscoped(0),
        invocation,
        kind,
        RenameNames {
            single: None,
            batch: Some(names),
        },
        cx,
    )
}

fn begin_write(
    plugin: &str,
    id: RequestId,
    invocation: u64,
    kind: Kind,
    names: RenameNames,
    cx: &mut App,
) -> Result<(), &'static str> {
    if !allowed(plugin, kind, cx) {
        return Err("permission_denied");
    }
    let invocations = &cx.global::<Host>().file_operations;
    let token = journal::id(invocations.epoch, invocation);
    let permit = invocations
        .commits
        .try_reserve(&Arc::from(plugin), 1)
        .ok_or("file_operation_busy")?;
    let root = invocations.root.clone().ok_or("file_journal_unavailable")?;
    let stage_local_copies = invocations.stage_local_copies;
    let package = cx.global::<Host>().loaded[plugin].package.clone();
    let scope = cx
        .global_mut::<Host>()
        .file_operations
        .pending
        .remove(plugin)
        .filter(|scope| scope.issued.elapsed() <= INVOCATION_LIFETIME)
        .ok_or("invalid_file_invocation")?;
    let activity = super::hold(plugin, cx);
    build_operation(&scope, names.single, names.batch).and_then(|op| {
        let receipt = Arc::new(Receipt {
            root,
            token,
            owner: journal::Owner {
                plugin: plugin.to_owned(),
                package,
                kind,
            },
            window: scope.owner.window_id(),
            phase: Mutex::new(Phase::AwaitingCommit),
            revoked: AtomicBool::new(false),
        });
        let active = &mut cx.global_mut::<Host>().file_operations.active;
        active.retain(|_, receipt| receipt.strong_count() != 0);
        active.insert(receipt.token.clone(), Arc::downgrade(&receipt));
        let view = scope.view.upgrade().ok_or("file_context_changed")?;
        let owner = scope
            .owner
            .downcast::<Workspace>()
            .ok_or("file_context_changed")?;
        owner
            .update(cx, |workspace, window, cx| {
                let (explorer, peer) = workspace
                    .plugin_file_panes(&view, cx)
                    .ok_or("file_context_changed")?;
                if !explorer.plugin_files_selected(&scope.sources)
                    || (kind.needs_peer() && peer != scope.destination.as_deref())
                {
                    return Err("file_context_changed");
                }
                view.update(cx, |view, cx| {
                    let report = Completion {
                        receipt,
                        id: id.clone(),
                        sources: scope.sources,
                        batch: scope.batch,
                        stage_local_copies,
                        _permit: permit,
                        _activity: activity,
                    };
                    view.run_plugin_file_op(op, report, window, cx)
                })
            })
            .unwrap_or(Err("file_context_changed"))
    })
}

fn owner_allowed(owner: &journal::Owner, plugin: &str, cx: &App) -> bool {
    owner.plugin == plugin
        && allowed(plugin, owner.kind, cx)
        && cx
            .global::<Host>()
            .loaded
            .get(plugin)
            .is_some_and(|loaded| loaded.package == owner.package)
}

pub(super) fn status(plugin: &str, id: RequestId, token: String, cx: &mut App) {
    if !journal::valid_id(&token) {
        respond_error(plugin, id, "invalid_file_invocation", cx);
        return;
    }
    let invocations = &cx.global::<Host>().file_operations;
    if let Some(receipt) = invocations.active.get(&token).and_then(Weak::upgrade)
        && owner_allowed(&receipt.owner, plugin, cx)
    {
        respond(plugin, id, receipt.payload(), cx);
        return;
    }
    let grants = [Kind::Rename, Kind::Copy, Kind::Move, Kind::Transform]
        .map(|kind| allowed(plugin, kind, cx));
    if !grants.iter().any(|granted| *granted) {
        respond_error(plugin, id, "permission_denied", cx);
        return;
    }
    let Some(root) = invocations.root.clone() else {
        respond_error(plugin, id, "file_journal_unavailable", cx);
        return;
    };
    let Some(permit) = invocations.reads.try_reserve(&Arc::from(plugin), 1) else {
        respond_error(plugin, id, "file_operation_busy", cx);
        return;
    };
    let plugin = plugin.to_owned();
    let package = cx.global::<Host>().loaded[&plugin].package.clone();
    let caller = plugin.clone();
    cx.spawn(async move |cx| {
        let token_for_disk = token.clone();
        let record = cx
            .background_executor()
            .spawn(async move {
                let _permit = permit;
                journal::resolve(
                    &root,
                    &token_for_disk,
                    |owner| {
                        let granted = match owner.kind {
                            Kind::Rename => grants[0],
                            Kind::Copy => grants[1],
                            Kind::Move => grants[2],
                            Kind::Transform => grants[3],
                        };
                        granted && owner.plugin == caller && owner.package == package
                    },
                    false,
                )
            })
            .await;
        cx.update(|cx| match record {
            Ok(Some((owner, mut payload))) if owner_allowed(&owner, &plugin, cx) => {
                payload["undo_available"] = json!(false);
                respond(&plugin, id, payload, cx);
            }
            Ok(_) => respond_error(&plugin, id, "invalid_file_invocation", cx),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                respond_error(&plugin, id, "invalid_file_invocation", cx);
            }
            Err(error) => {
                log::warn!("Cannot read plugin operation receipt: {error}");
                respond_error(&plugin, id, "file_journal_unavailable", cx);
            }
        });
    })
    .detach();
}

fn build_operation(
    scope: &Scope,
    new_name: Option<String>,
    new_names: Option<Vec<String>>,
) -> Result<FileOp, &'static str> {
    match (scope.kind, new_name, new_names, &scope.destination) {
        (Kind::Rename, Some(new_name), None, None) if scope.sources.len() == 1 => {
            let path = &scope.sources[0];
            if !valid_rename(path, &new_name) {
                return Err("invalid_file_operation");
            }
            Ok(FileOp::Rename {
                path: path.clone(),
                new_name,
            })
        }
        (Kind::Rename, None, Some(names), None) if scope.batch => {
            batch_rename(&scope.sources, names)
        }
        (Kind::Copy, None, None, Some(dest)) => Ok(FileOp::Copy {
            sources: scope.sources.clone(),
            dest: dest.clone(),
        }),
        (Kind::Move, None, None, Some(dest)) => Ok(FileOp::Move {
            sources: scope.sources.clone(),
            dest: dest.clone(),
        }),
        _ => Err("invalid_file_operation"),
    }
}

fn valid_rename(path: &Path, new_name: &str) -> bool {
    new_name.trim() == new_name
        && iris_core::path::validate_file_name(new_name).is_ok()
        && path.file_name().and_then(|name| name.to_str()) != Some(new_name)
}

fn batch_rename(sources: &[PathBuf], names: Vec<String>) -> Result<FileOp, &'static str> {
    if sources.len() != names.len() {
        return Err("invalid_file_operation");
    }
    let mut targets = BTreeSet::new();
    for (source, name) in sources.iter().zip(&names) {
        if !valid_rename(source, name) || !targets.insert(name.to_lowercase()) {
            return Err("invalid_file_operation");
        }
        let target = source.with_file_name(name);
        if sources
            .iter()
            .any(|other| other != source && iris_core::path::same(&target, other))
        {
            return Err("invalid_file_operation");
        }
    }
    Ok(FileOp::RenameMany {
        items: sources.iter().cloned().zip(names).collect(),
    })
}

enum Phase {
    AwaitingCommit,
    Committing,
    NeedsReconciliation,
    Done(Value),
}

struct Receipt {
    root: PathBuf,
    token: String,
    owner: journal::Owner,
    window: WindowId,
    phase: Mutex<Phase>,
    revoked: AtomicBool,
}

impl Receipt {
    fn allowed(&self, cx: &App) -> bool {
        owner_allowed(&self.owner, &self.owner.plugin, cx)
    }

    fn payload(&self) -> Value {
        let status = match &*self.phase.lock() {
            Phase::AwaitingCommit => "awaiting_commit",
            Phase::Committing => "committing",
            Phase::NeedsReconciliation => "needs_reconciliation",
            Phase::Done(payload) => return payload.clone(),
        };
        json!({"status": status, "operation_id": self.token, "undo_available": false})
    }
}

pub(crate) struct Completion {
    receipt: Arc<Receipt>,
    id: RequestId,
    sources: Vec<PathBuf>,
    batch: bool,
    stage_local_copies: bool,
    _permit: Permit,
    _activity: Option<super::delivery::Lease>,
}

impl Completion {
    pub(crate) fn execute(
        &self,
        op: &FileOp,
        progress: &Arc<crate::shell::OpProgress>,
        run: impl FnOnce(&mut Commit) -> crate::explorer::ops::JobOutcome,
    ) -> crate::explorer::ops::JobOutcome {
        let mut commit = match self.begin(op) {
            Ok(commit) => commit,
            Err(error) => return (Err(error.into()), None, false, None, None),
        };
        let outcome = if self.can_start() {
            let Ok(outcome) =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&mut commit)))
            else {
                self.needs_reconciliation();
                return (
                    Err(crate::explorer::ops::job_crashed()),
                    None,
                    false,
                    None,
                    None,
                );
            };
            outcome
        } else {
            (Ok(OpOutcome::Cancelled), None, false, None, None)
        };
        let (result, undo, handed_off, landed, _) = outcome;
        let recorded = progress
            .item_results
            .get()
            .map_or_default(|items| std::mem::take(&mut *items.lock()));
        self.settle(commit, &result, undo.is_some(), &recorded);
        (result, undo, handed_off, landed, None)
    }

    pub(crate) fn allowed(&self, cx: &App) -> bool {
        self.can_start() && self.receipt.allowed(cx)
    }

    pub(crate) fn can_start(&self) -> bool {
        !self.receipt.revoked.load(Ordering::Acquire)
    }

    pub(crate) fn cancelled(&self, cx: &App) {
        *self.receipt.phase.lock() =
            Phase::Done(self.result_payload(&Ok(OpOutcome::Cancelled), false, &[], true));
        self.finish(false, cx);
    }

    pub(crate) fn tracks_items(&self) -> bool {
        self.batch
    }

    pub(crate) fn subject(&self) -> Option<(String, usize)> {
        let name = self.sources.first()?.file_name()?.to_str()?.to_owned();
        Some((name, self.sources.len()))
    }

    pub(crate) fn begin(&self, op: &FileOp) -> io::Result<Commit> {
        let intent = match op {
            FileOp::Rename { path, new_name } => {
                vec![(path.clone(), path.with_file_name(new_name))]
            }
            FileOp::RenameMany { items } => items
                .iter()
                .map(|(path, name)| (path.clone(), path.with_file_name(name)))
                .collect(),
            FileOp::Copy { sources, dest } | FileOp::Move { sources, dest } => sources
                .iter()
                .filter_map(|path| Some((path.clone(), dest.join(path.file_name()?))))
                .collect(),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "unsupported plugin write",
                ));
            }
        };
        let record = journal::Record {
            owner: self.receipt.owner.clone(),
            intent,
            result: None,
            staged: Vec::new(),
        };
        let writer =
            journal::Writer::new(&self.receipt.root, &self.receipt.token).and_then(|guard| {
                journal::save(&self.receipt.root, &self.receipt.token, &record, true)?;
                Ok(guard)
            });
        let writer = writer.inspect_err(|_| {
            *self.receipt.phase.lock() = Phase::Done(json!({
                "status": "journal_unavailable", "operation_id": self.receipt.token, "undo_available": false,
            }));
        })?;
        *self.receipt.phase.lock() = Phase::Committing;
        Ok(Commit(record, writer))
    }

    pub(crate) fn settle(
        &self,
        Commit(mut record, mut writer): Commit,
        result: &Result<OpOutcome, ShellError>,
        undo: bool,
        recorded: &[FileItemResult],
    ) {
        let payload = self.result_payload(result, undo, recorded, false);
        record.result = Some(payload.clone());
        let phase = match journal::save(&self.receipt.root, &self.receipt.token, &record, false) {
            Ok(()) => {
                writer.settled();
                Phase::Done(payload)
            }
            Err(error) => {
                log::warn!("Cannot finalize plugin write receipt: {error}");
                Phase::NeedsReconciliation
            }
        };
        *self.receipt.phase.lock() = phase;
    }

    pub(crate) fn needs_reconciliation(&self) {
        *self.receipt.phase.lock() = Phase::NeedsReconciliation;
    }

    pub(crate) fn finish(&self, undo: bool, cx: &App) {
        if self.can_start() && self.receipt.allowed(cx) {
            let mut payload = self.receipt.payload();
            payload["undo_available"] = json!(undo);
            respond(&self.receipt.owner.plugin, self.id.clone(), payload, cx);
        }
    }

    fn result_payload(
        &self,
        result: &Result<OpOutcome, ShellError>,
        undo: bool,
        recorded: &[FileItemResult],
        not_started: bool,
    ) -> Value {
        let status = match result {
            Ok(OpOutcome::Done)
                if undo
                    || recorded
                        .iter()
                        .any(|item| matches!(item.outcome, FileItemOutcome::Done(_))) =>
            {
                "done"
            }
            Ok(OpOutcome::Done) => "no_recorded_change",
            Ok(OpOutcome::Cancelled) | Err(ShellError::Stopped { .. }) => "cancelled",
            Err(_) => "failed",
        };
        let mut payload = json!({
            "status": status, "undo_available": undo, "operation_id": self.receipt.token,
        });
        if self.batch {
            payload["items"] = json!(
                self.sources
                    .iter()
                    .map(|source| item_result(source, recorded, not_started))
                    .collect::<Vec<_>>()
            );
        }
        payload
    }
}

/// An intent persisted before the file worker can mutate its targets.
pub(crate) struct Commit(journal::Record, journal::Writer);

impl Commit {
    pub(crate) fn transfer(
        &mut self,
        report: &Completion,
        settled: &crate::shell::SettledOp,
        progress: &Arc<crate::shell::OpProgress>,
    ) -> Option<(Result<OpOutcome, ShellError>, Option<crate::shell::Undo>)> {
        if !report.can_start() {
            return Some((Ok(OpOutcome::Cancelled), None));
        }
        if !report.stage_local_copies {
            return None;
        }
        staged_copy::copy_new(&mut self.0, report, settled, progress)
    }
}

fn item_result(source: &Path, recorded: &[FileItemResult], not_started: bool) -> Value {
    let outcome = recorded
        .iter()
        .rev()
        .find(|record| iris_core::path::same(source, &record.source))
        .map(|record| &record.outcome);
    let (status, destination) = match outcome {
        Some(FileItemOutcome::Done(path)) => ("done", path.as_deref()),
        Some(FileItemOutcome::Skipped) => ("skipped", None),
        Some(FileItemOutcome::Cancelled) => ("cancelled", None),
        Some(FileItemOutcome::Failed) => ("failed", None),
        None if not_started => ("not_processed", None),
        None => ("not_reported", None),
    };
    json!({"source": source, "status": status, "destination": destination})
}

/// The name conflict dialog removes skipped items before the copy engine can report them.
pub(crate) fn record_skipped(
    original: &FileOp,
    settled: Option<&FileOp>,
    progress: &crate::shell::OpProgress,
) {
    let Some(results) = progress.item_results.get() else {
        return;
    };
    let (FileOp::Copy { sources, .. } | FileOp::Move { sources, .. }) = original else {
        return;
    };
    let kept: std::collections::HashSet<&Path> = match settled {
        Some(FileOp::Copy { sources, .. } | FileOp::Move { sources, .. }) => {
            sources.iter().map(PathBuf::as_path).collect()
        }
        _ => std::collections::HashSet::new(),
    };
    results.lock().extend(
        sources
            .iter()
            .filter(|source| !kept.contains(source.as_path()))
            .map(|source| FileItemResult {
                source: source.clone(),
                outcome: FileItemOutcome::Skipped,
            }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_items_skipped_by_the_host_conflict_dialog() {
        let skipped = PathBuf::from(r"C:\source\skip.txt");
        let kept = PathBuf::from(r"C:\source\keep.txt");
        let dest = PathBuf::from(r"C:\destination");
        let original = FileOp::Copy {
            sources: vec![skipped.clone(), kept.clone()],
            dest: dest.clone(),
        };
        let settled = FileOp::Copy {
            sources: vec![kept],
            dest,
        };
        let progress = crate::shell::OpProgress::default();
        let results = progress.item_results.get_or_init(Default::default);
        record_skipped(&original, Some(&settled), &progress);
        assert_eq!(
            results.lock().as_slice(),
            &[FileItemResult {
                source: skipped,
                outcome: FileItemOutcome::Skipped,
            }]
        );
    }

    #[test]
    fn plugin_file_target_is_a_single_direct_file_and_a_distinct_peer() {
        let dir = Path::new(r"C:\work");
        let peer = Path::new(r"C:\out");
        let selection = [(dir.join("a.txt"), false)];
        assert_eq!(
            targets(Kind::Copy, false, Some(dir), &selection, Some(peer)),
            Some(selection.as_slice())
        );
        assert!(targets(Kind::Move, false, Some(dir), &selection, None).is_none());
        assert!(
            targets(
                Kind::Move,
                false,
                Some(dir),
                &selection,
                Some(Path::new(r"c:\WORK"))
            )
            .is_none()
        );
        assert!(
            targets(
                Kind::Rename,
                true,
                Some(dir),
                &[(dir.join("sub"), true)],
                None
            )
            .is_none()
        );
        assert!(
            targets(
                Kind::Rename,
                true,
                Some(dir),
                &[(dir.join("sub\\a.txt"), false)],
                None
            )
            .is_none()
        );
        assert!(!drive_path(Path::new(r"C:\work\a.txt:hidden")));
        assert!(!drive_path(Path::new(r"\\server\share\a.txt")));
        assert!(!drive_path(Path::new(r"C:\work\..\a.txt")));
    }
}
