use super::*;
use crate::components::{Button, Dialog, DialogButtons};
use crate::theme;
use gpui::{ClickEvent, WeakEntity};

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

pub(super) struct WorkMeter {
    pub(super) view: Arc<crate::shell::OpProgress>,
    started: Instant,
}

impl Default for WorkMeter {
    fn default() -> Self {
        let view = Arc::default();
        crate::uninstall::busy::track_archive_work(&view);
        Self {
            view,
            started: Instant::now(),
        }
    }
}

impl WorkMeter {
    pub(super) fn progress(&self, progress: archive_tools::ExtractProgress) {
        self.view
            .work_total
            .store(progress.total, Ordering::Relaxed);
        self.view.work_done.store(progress.done, Ordering::Relaxed);
    }
    pub(super) fn stop(&self) {
        self.view.cancel.store(true, Ordering::Relaxed);
    }
    pub(super) fn visible(&self) -> bool {
        self.started.elapsed() >= Duration::from_millis(600)
    }
    pub(super) fn cancelled(&self) -> bool {
        self.view.cancel.load(Ordering::Relaxed)
    }
}

pub(super) struct Incoming {
    pub(super) paths: Vec<PathBuf>,
    held: Vec<PathBuf>,
}

impl Incoming {
    fn from_paths(paths: Vec<PathBuf>, external: bool) -> Self {
        if !external {
            return Self {
                paths,
                held: Vec::new(),
            };
        }
        let (staged, _) = crate::explorer::hold_temp_drop(paths.clone());
        let held = paths
            .iter()
            .zip(&staged)
            .filter(|(a, b)| a != b)
            .map(|(_, b)| b.clone())
            .collect();
        Self {
            paths: staged,
            held,
        }
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        let held = std::mem::take(&mut self.held);
        if held.is_empty() {
            return;
        }
        crate::platform::spawn_thread("archive-drop-cleanup", move || {
            for path in held {
                if path.is_dir() {
                    let _ = std::fs::remove_dir_all(&path);
                } else {
                    let _ = std::fs::remove_file(&path);
                }
                if let Some(parent) = path.parent() {
                    let _ = std::fs::remove_dir(parent);
                }
            }
        });
    }
}

#[derive(Clone)]
pub(super) enum Retry {
    Test,
    Remember,
    Export(Export, PathBuf),
    Copy(Export),
}

#[derive(Clone)]
pub(crate) struct Export {
    source: PathBuf,
    kind: ArchiveKind,
    roots: HashSet<String>,
    encoding: archive_tools::NameEncoding,
    password: Option<String>,
    shell: Arc<dyn Shell>,
}

pub(crate) struct Staged {
    pub(crate) paths: Vec<PathBuf>,
    lease: Option<std::fs::File>,
    _activity: Option<std::os::windows::io::OwnedHandle>,
}

// A flight lives only while callers are staging the same snapshot. The
// clipboard and drag consumers keep their independent cache leases.
#[derive(PartialEq, Eq)]
struct StageKey {
    source: PathBuf,
    stamp: (u64, std::time::SystemTime),
    kind: ArchiveKind,
    encoding: u32,
    roots: Vec<String>,
}
#[derive(Default)]
struct Flight(parking_lot::Mutex<Option<Vec<PathBuf>>>);

fn flight(key: StageKey) -> Arc<Flight> {
    use std::sync::Weak;
    static ACTIVE: parking_lot::Mutex<Vec<(StageKey, Weak<Flight>)>> =
        parking_lot::Mutex::new(Vec::new());
    let mut active = ACTIVE.lock();
    active.retain(|(_, slot)| slot.strong_count() > 0);
    if let Some(work) = active
        .iter()
        .find(|(k, _)| *k == key)
        .and_then(|(_, slot)| slot.upgrade())
    {
        return work;
    }
    let work = Arc::new(Flight::default());
    active.push((key, Arc::downgrade(&work)));
    work
}

impl Export {
    #[cfg(test)]
    pub(crate) fn zip_fixture(source: PathBuf, roots: HashSet<String>) -> Self {
        Self {
            source,
            roots,
            kind: ArchiveKind::Zip,
            encoding: crate::archive_tools::NameEncoding::default(),
            shell: Arc::new(crate::tests::FakeShell::default()),
            password: None,
        }
    }

    pub(crate) fn stage(&self) -> Result<Staged, ArchiveError> {
        self.stage_with(&WorkMeter::default())
    }

    fn stage_with(&self, meter: &WorkMeter) -> Result<Staged, ArchiveError> {
        let lease = archive_tools::use_cache()?;
        let activity = crate::uninstall::busy::Work::Transfer.hold();
        let version = || {
            let meta = std::fs::metadata(&self.source).ok()?;
            Some((meta.len(), meta.modified().ok()?))
        };
        // Do not share password-protected reads or a multipart set whose
        // other volumes may change independently.
        let stamp = if self.password.is_none()
            && !matches!(
                self.kind,
                ArchiveKind::SplitZip | ArchiveKind::SplitSevenZip | ArchiveKind::Rar
            ) {
            version()
        } else {
            None
        };
        let work = stamp.map(|stamp| {
            let mut roots: Vec<_> = self.roots.iter().cloned().collect();
            roots.sort_unstable();
            flight(StageKey {
                source: self.source.clone(),
                stamp,
                kind: self.kind,
                encoding: self.encoding.0,
                roots,
            })
        });
        let paths = if let Some(work) = work {
            let mut slot = loop {
                if meter.cancelled() {
                    return Err(ArchiveError::Component {
                        message: t!("confirm.cancel").into_owned(),
                        unsupported: false,
                    });
                }
                if let Some(slot) = work.0.try_lock_for(Duration::from_millis(40)) {
                    break slot;
                }
            };
            match slot.as_ref() {
                Some(paths) if version() == stamp && paths.iter().all(|p| p.exists()) => {
                    paths.clone()
                }
                _ => {
                    let paths = self.extract_paths(meter)?;
                    if version() == stamp {
                        *slot = Some(paths.clone());
                    }
                    paths
                }
            }
        } else {
            self.extract_paths(meter)?
        };
        Ok(Staged {
            paths,
            lease,
            _activity: activity,
        })
    }

    fn extract_paths(&self, meter: &WorkMeter) -> Result<Vec<PathBuf>, ArchiveError> {
        let temp = archive_tools::member_directory()?;
        let content = temp.path();
        let result = archive_tools::extract(
            &self.source,
            content,
            self.kind,
            &archive_tools::ExtractOptions {
                test_only: false,
                cancel: &meter.view.cancel,
                progress: &|p| meter.progress(p),
                decode_legacy: &|b| self.encoding.decode(&*self.shell, b),
                password: self.password.as_deref(),
                workers: 1,
                member: None,
                selection: Some(&self.roots),
            },
        )?;
        if result.cancelled {
            return Err(ArchiveError::Component {
                message: t!("confirm.cancel").into_owned(),
                unsupported: false,
            });
        }
        let paths: Option<Vec<_>> = self
            .roots
            .iter()
            .map(|root| {
                let rel =
                    iris_core::archive::safe_relative_path(root.as_bytes(), &|_| String::new())?;
                let path = content.join(rel);
                path.exists().then_some(path)
            })
            .collect();
        let error = || ArchiveError::Component {
            message: t!("archive.member_unavailable").into_owned(),
            unsupported: false,
        };
        let paths = paths.ok_or_else(error)?;
        if paths.is_empty() || result.skipped_existing != 0 {
            return Err(error());
        }
        if let Some(zone) = crate::platform::sys::read_zone(&self.source) {
            let mut pending = paths.clone();
            while let Some(path) = pending.pop() {
                let report = |source| ArchiveError::Read {
                    path: path.clone(),
                    source,
                };
                let meta = std::fs::symlink_metadata(&path).map_err(report)?;
                if meta.is_dir() {
                    for entry in std::fs::read_dir(&path).map_err(report)? {
                        pending.push(entry.map_err(report)?.path());
                    }
                } else if meta.is_file() {
                    crate::platform::sys::write_zone(&path, &zone);
                }
            }
        }
        let _ = temp.keep();
        Ok(paths)
    }
}

#[derive(Clone)]
pub(crate) struct ArchiveDrag {
    page: WeakEntity<ArchivePage>,
    folder: String,
    index: usize,
    export: Arc<std::sync::OnceLock<Export>>,
}

impl ArchiveDrag {
    pub(super) fn new(page: WeakEntity<ArchivePage>, folder: String, index: usize) -> Self {
        Self {
            page,
            folder,
            index,
            export: Arc::default(),
        }
    }

    fn snapshot(&self, cx: &App) -> Option<Export> {
        if let Some(export) = self.export.get() {
            return Some(export.clone());
        }
        let entity = self.page.upgrade()?;
        let page = entity.read(cx);
        if page.folder != self.folder || page.rows().get(self.index).is_none() {
            return None;
        }
        let rows = page.rows();
        let selected = page.drag_rows(&self.folder, rows, self.index, cx);
        Some(page.export(selected))
    }

    pub(super) fn start(&self, grab: gpui::Point<gpui::Pixels>, cx: &mut App) -> Entity<DragCard> {
        let export = self.snapshot(cx);
        let label = export.as_ref().map_or_default(|e| {
            if e.roots.len() == 1 {
                e.roots
                    .iter()
                    .next()
                    .and_then(|root| root.rsplit('/').next())
                    .unwrap_or_default()
                    .to_owned()
            } else {
                tn!("info.items", e.roots.len()).into_owned()
            }
        });
        if let Some(export) = export {
            let _ = self.export.set(export.clone());
            crate::explorer::PendingDragOut::archive(export, self.clone(), cx);
        }
        cx.new(|_| DragCard { label, grab })
    }

    pub(crate) fn failed(&self, error: ArchiveError, window: &mut Window, cx: &mut App) {
        let _ = self.page.update(cx, |p, cx| {
            match archive_tools::password_error(p.kind, error) {
                e @ (ArchiveError::Encrypted | ArchiveError::WrongPassword) => {
                    p.retry = Some(Retry::Remember);
                    p.ask_password(None, matches!(e, ArchiveError::WrongPassword), window, cx);
                }
                e => p.error = Some(e.to_string()),
            }
            cx.notify();
        });
    }

    pub(crate) fn extract_into(&self, dest: PathBuf, window: &mut Window, cx: &mut App) {
        if let Some(export) = self.snapshot(cx) {
            let _ = self.page.update(cx, |page, cx| {
                page.work(Retry::Export(export, dest), window, cx);
            });
        }
    }
}

pub(super) struct DragCard {
    label: String,
    grab: gpui::Point<gpui::Pixels>,
}

impl gpui::Render for DragCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = div()
            .flex()
            .flex_col()
            .gap(theme::s_2())
            .p(theme::s_8())
            .rounded(theme::r_8())
            .bg(theme::overlay())
            .shadow(theme::elev_float())
            .text_color(theme::text())
            .child(self.label.clone())
            .children(crate::explorer::archive_drop_hint(window, cx, false));
        div()
            .pl(self.grab.x + theme::s_12())
            .pt(self.grab.y + theme::s_12())
            .child(card)
    }
}

impl Drop for ArchivePage {
    fn drop(&mut self) {
        if let Some(meter) = &self.work_meter {
            meter.stop();
        }
    }
}

impl ArchivePage {
    pub(super) fn begin_work(&mut self, cx: &mut Context<Self>) -> Arc<WorkMeter> {
        let meter = Arc::new(WorkMeter::default());
        self.work_meter = Some(std::sync::Arc::clone(&meter));
        let polling = Arc::downgrade(&meter);
        cx.spawn(async move |this, cx| {
            let mut previous = None;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(180))
                    .await;
                let Some(meter) = polling.upgrade() else {
                    break;
                };
                let progress = (
                    meter.visible(),
                    meter.view.work_done.load(Ordering::Relaxed),
                );
                if previous != Some(progress) {
                    previous = Some(progress);
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }
        })
        .detach();
        meter
    }

    fn export(&self, rows: Vec<&Row>) -> Export {
        Export {
            source: self.path.clone(),
            kind: self.kind,
            encoding: self.encoding,
            password: self.password.clone(),
            shell: Arc::clone(&self.shell),
            roots: rows
                .iter()
                .map(|row| {
                    row.target
                        .split('/')
                        .filter(|p| !p.is_empty() && *p != ".")
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .collect(),
        }
    }

    pub(super) fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opening || self.reading || self.prompt.is_some() || self.pending_add.is_some() {
            return;
        }
        let shell = std::sync::Arc::clone(&self.shell);
        let folder = self.folder.clone();
        let (tx, rx) = flume::bounded(1);
        crate::platform::spawn_thread("archive-paste", move || {
            let _ = tx.send(shell.clipboard_files());
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.recv_async().await else {
                return;
            };
            let _ = this.update_in(cx, |p, w, cx| match result {
                Ok(Some((files, _))) => p.offer_add(files.paths, false, folder, w, cx),
                Err(e) => {
                    p.error = Some(e.to_string());
                    cx.notify();
                }
                Ok(None) => {}
            });
        })
        .detach();
    }

    pub(super) fn copy_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = &self.list.read(cx).selection;
        if selection.is_empty() {
            return;
        }
        let export = self.export(
            self.rows()
                .iter()
                .filter(|r| selection.contains(&r.entry.name))
                .collect(),
        );
        self.work(Retry::Copy(export), window, cx);
    }

    #[expect(
        clippy::too_many_lines,
        reason = "describes the operation and its completion in one place"
    )]
    pub(super) fn work(&mut self, job: Retry, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(job, Retry::Remember) {
            self.notice = Some(t!("archive.repeat_drag").into_owned());
            cx.notify();
            return;
        }
        if self.opening || self.reading || self.pending_add.is_some() {
            return;
        }
        self.opening = true;
        let meter = self.begin_work(cx);
        self.error = None;
        let testing = matches!(job, Retry::Test);
        self.notice = Some(
            if testing {
                t!("archive.testing")
            } else {
                t!("op.extract")
            }
            .into_owned(),
        );
        let path = self.path.clone();
        let kind = self.kind;
        let encoding = self.encoding;
        let shell = Arc::clone(&self.shell);
        let password = self.password.clone();
        let retry = job.clone();
        let (tx, rx) = flume::bounded(1);
        crate::platform::spawn_thread("archive-transfer", move || {
            let result = (|| match job {
                Retry::Remember => unreachable!(),
                Retry::Test => {
                    let scratch = tempfile::tempdir().map_err(|source| ArchiveError::Create {
                        path: std::env::temp_dir(),
                        source,
                    })?;
                    let result = archive_tools::extract(
                        &path,
                        scratch.path(),
                        kind,
                        &archive_tools::ExtractOptions {
                            test_only: true,
                            selection: None,
                            member: None,
                            workers: 1,
                            password: password.as_deref(),
                            decode_legacy: &|b| encoding.decode(&*shell, b),
                            progress: &|p| meter.progress(p),
                            cancel: &meter.view.cancel,
                        },
                    )?;
                    Ok((
                        None,
                        Some(
                            t!(
                                "archive.tested",
                                count = result.files,
                                skipped = result.skipped_unsafe
                            )
                            .into_owned(),
                        ),
                    ))
                }
                Retry::Export(mut data, destination) => {
                    data.password = password;
                    Ok((Some((data.stage_with(&meter)?, destination)), None))
                }
                Retry::Copy(mut data) => {
                    data.password = password;
                    let staged = data.stage_with(&meter)?;
                    shell
                        .set_clipboard_files(&crate::shell::ClipboardFiles {
                            paths: staged.paths,
                            cut: false,
                        })
                        .map_err(|e| ArchiveError::Component {
                            message: e.to_string(),
                            unsupported: false,
                        })?;
                    Ok((None, None))
                }
            })()
            .map_err(|e| archive_tools::password_error(kind, e));
            let _ = tx.send(result);
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.recv_async().await;
            let _ = this.update_in(cx, |page, window, cx| {
                page.opening = false;
                let stopped = page.work_meter.take().is_some_and(|m| m.cancelled());
                page.notice = None;
                if stopped {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(Ok((transfer, message))) => {
                        page.notice = message;
                        if let Some((staged, dest)) = transfer {
                            page.host.update(cx, |v, cx| {
                                v.run_transfer_with_lease(
                                    staged.paths,
                                    dest,
                                    false,
                                    staged.lease,
                                    cx,
                                );
                            });
                        }
                    }
                    Ok(Err(e @ (ArchiveError::Encrypted | ArchiveError::WrongPassword))) => {
                        page.retry = Some(retry);
                        page.ask_password(
                            None,
                            matches!(e, ArchiveError::WrongPassword),
                            window,
                            cx,
                        );
                    }
                    Ok(Err(e)) => page.error = Some(e.to_string()),
                    Err(_) => page.error = Some(t!("archive.component_error").into_owned()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn can_add(&self) -> bool {
        self.read_only_reason().is_none()
            && !self.opening
            && !self.reading
            && self.pending_add.is_none()
            && self.destination.is_none()
            && self.prompt.is_none()
    }

    pub(super) fn drop_here(
        &self,
        d: gpui::Stateful<gpui::Div>,
        folder: String,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let writable = self.can_add();
        let move_folder = folder.clone();
        let archive_name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let destination = if folder.is_empty() {
            archive_name.into_owned()
        } else {
            format!("{archive_name}/{folder}")
        };
        let add_label: gpui::SharedString =
            t!("archive.drag_compress", dest = destination.as_str())
                .into_owned()
                .into();
        let move_label: gpui::SharedString = t!("archive.drag_move", dest = destination)
            .into_owned()
            .into();
        let source = cx.entity_id();
        let d = d
            .on_drag_move::<ArchiveDrag>(move |e, window, cx| {
                if writable && e.drag(cx).page.entity_id() == source {
                    crate::explorer::report_archive_drop(
                        e,
                        window,
                        move_label.clone(),
                        crate::assets::Icon::Folder,
                        false,
                        cx,
                    );
                }
            })
            .on_drop(cx.listener(move |page, drag: &ArchiveDrag, w, cx| {
                if drag.page.entity_id() == cx.entity_id()
                    && let Some(export) = drag.export.get()
                {
                    page.relocate(export.clone(), move_folder.clone(), w, cx);
                }
                cx.stop_propagation();
            }));
        crate::explorer::archive_target(
            d,
            writable,
            add_label,
            cx,
            move |page, paths, external, w, cx| {
                page.offer_add(paths, external, folder.clone(), w, cx);
            },
        )
    }

    fn relocate(
        &mut self,
        data: Export,
        dest: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reading || self.opening || self.pending_add.is_some() {
            return;
        }
        if let Some(reason) = self.read_only_reason() {
            self.problem(reason, None, window, cx);
            cx.notify();
            return;
        }
        let meter = self.begin_work(cx);
        self.opening = true;
        self.notice = Some(t!("op.move").into_owned());
        self.error = None;
        let (tx, rx) = flume::bounded(1);
        crate::platform::spawn_thread("archive-move", move || {
            let result = archive_tools::move_members(
                &data.source,
                data.kind,
                &data.roots,
                &dest,
                &meter.view.cancel,
                &|b| data.encoding.decode(&*data.shell, b),
            );
            let _ = tx.send(result);
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.recv_async().await;
            let _ = this.update_in(cx, |p, w, cx| {
                p.opening = false;
                p.notice = None;
                let stopped = p.work_meter.take().is_some_and(|m| m.cancelled());
                if stopped {
                    p.reload(None, w, cx);
                    return;
                }
                match result {
                    Ok(Ok(())) => p.reload(None, w, cx),
                    Ok(Err(e)) => p.problem(e.to_string(), None, w, cx),
                    Err(_) => p.problem(t!("archive.component_error").into_owned(), None, w, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn offer_add(
        &mut self,
        paths: Vec<PathBuf>,
        external: bool,
        folder: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.opening
            || self.reading
            || self.pending_add.is_some()
            || self.prompt.is_some()
            || self.destination.is_some()
        {
            return;
        }
        if let Some(reason) = self.read_only_reason() {
            self.problem(reason, None, w, cx);
        } else if !paths.is_empty() {
            self.pending_add = Some((Incoming::from_paths(paths, external), folder));
            w.focus(&self.add_focus, cx);
        }
        cx.notify();
    }

    pub(super) fn add_dialog(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (paths, folder) = self.pending_add.as_ref()?;
        let archive = self.path.file_name().unwrap_or_default().to_string_lossy();
        let name = if folder.is_empty() {
            archive.into_owned()
        } else {
            format!("{archive}/{folder}")
        };
        let weak = cx.weak_entity();
        Some(
            Dialog::new("archive-add", t!("archive.add").into_owned())
                .focus_scope(&self.add_focus)
                .message(
                    t!(
                        "archive.confirm_add",
                        count = paths.paths.len(),
                        name = name
                    )
                    .into_owned(),
                )
                .on_cancel(move |w, cx| {
                    let _ = weak.update(cx, |p, cx| {
                        p.pending_add = None;
                        w.focus(&p.focus, cx);
                        cx.notify();
                    });
                })
                .buttons(DialogButtons::new(
                    Button::new("archive-add-cancel", t!("confirm.cancel").into_owned()).on_click(
                        cx.listener(|p, _: &ClickEvent, w, cx| {
                            p.pending_add = None;
                            w.focus(&p.focus, cx);
                            cx.notify();
                        }),
                    ),
                    Button::new("archive-add-ok", t!("archive.add").into_owned())
                        .on_click(cx.listener(|p, _: &ClickEvent, w, cx| p.add(w, cx))),
                ))
                .into_any_element(),
        )
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((paths, folder)) = self.pending_add.take() else {
            return;
        };
        window.focus(&self.focus, cx);
        let meter = self.begin_work(cx);
        self.opening = true;
        self.error = None;
        self.notice = Some(t!("archive.adding").into_owned());
        let path = self.path.clone();
        let shell = Arc::clone(&self.shell);
        let encoding = self.encoding;
        let (tx, rx) = flume::bounded(1);
        crate::platform::spawn_thread("archive-add", move || {
            let result = archive_tools::add_files(
                &paths.paths,
                &path,
                &folder,
                &|b| encoding.decode(&*shell, b),
                &archive_tools::CompressOptions {
                    local_time: &|t| shell.local_parts(t),
                    progress: &|p| meter.progress(p),
                    cancel: &meter.view.cancel,
                },
            );
            drop(paths);
            let _ = tx.send(result);
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.recv_async().await;
            let _ = this.update_in(cx, |p, w, cx| {
                p.opening = false;
                p.notice = None;
                let stopped = p.work_meter.take().is_some_and(|m| m.cancelled());
                if stopped {
                    p.reload(None, w, cx);
                    return;
                }
                match result {
                    Ok(Ok(_)) => p.reload(None, w, cx),
                    Ok(Err(e)) => p.problem(e.to_string(), None, w, cx),
                    Err(_) => p.problem(t!("archive.component_error").into_owned(), None, w, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
