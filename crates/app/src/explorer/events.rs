//! The tab's event loop: results from the background (listings, watcher changes, places,
//! search, folder sizes...) handled on the UI thread, and arriving at a folder once its listing
//! is in.

use rust_i18n::t;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Context, ScrollStrategy};
use iris_core::net::FailKind;
use iris_core::{
    DeltaOutcome, DirModel, Entry, Gen, History, IoEvent, Location, NavKind, Selection, SortSpec,
};

use super::{
    AppEvent, BitLockerRequest, DeltaMerge, ErrorAction, Explorer, ExplorerEvent, FailedNav,
    PendingNav, StartClock, cloud, short_path, spawn_thread,
};
use crate::shell::Place;

impl Explorer {
    #[expect(clippy::too_many_lines, reason = "one short arm per background event")]
    pub(super) fn handle_event(&mut self, event: AppEvent, cx: &mut Context<Self>) {
        match event {
            AppEvent::Places(generation, places) => {
                if generation != self.places_generation.get() {
                    return;
                }
                self.cancel_disk_space();
                // The first places of a window: Quick Access pins from File Explorer (#45).
                crate::quick_access::refresh(&self.services.shell, places.clone(), cx);
                self.bitlocker_drive_removed(&places, cx);
                self.places = places.into();
                self.folder_view_on_places(cx);
                cx.notify();
            }
            AppEvent::ShellCommandDone => {
                let places = self.places.to_vec();
                crate::quick_access::refresh_after_command(&self.services.shell, places, cx);
            }
            AppEvent::DiskSpace(request, spaces) => {
                let pending = self.disk_space_request.get_mut();
                if !pending
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &request))
                {
                    return;
                }
                *pending = None;
                // A drive's new space, where it changed.
                let news = |place: &Place| match place.kind {
                    crate::shell::PlaceKind::Drive { space, .. } => spaces
                        .iter()
                        .find(|(root, _)| *root == place.path)
                        .map(|(_, now)| *now)
                        .filter(|now| space != Some(*now)),
                    _ => None,
                };
                // The list is shared with what drew it last: copied only when a space changed.
                if self.places.iter().any(|p| news(p).is_some()) {
                    for place in Arc::make_mut(&mut self.places) {
                        if let Some(now) = news(place)
                            && let crate::shell::PlaceKind::Drive { space, .. } = &mut place.kind
                        {
                            *space = Some(now);
                        }
                    }
                    cx.notify();
                }
            }
            AppEvent::OpenFailed { path, error } => {
                let name = path.file_name().unwrap_or(path.as_os_str());
                self.error = Some(
                    t!(
                        "error.open_failed",
                        name = name.to_string_lossy(),
                        error = error
                    )
                    .into_owned(),
                );
                cx.notify();
            }
            AppEvent::OpenFolder(path) => self.navigate(path, NavKind::New, cx),
            AppEvent::FolderShortcutResolved(generation, path, target) => {
                self.finish_folder_shortcut(generation, path, target, cx);
            }
            AppEvent::OpenArchive(path) => cx.emit(ExplorerEvent::OpenArchive(path)),
            AppEvent::RevealPath(path) => match (path.parent(), path.file_name()) {
                (Some(parent), Some(name)) => self.navigate_selecting(
                    parent.to_path_buf(),
                    NavKind::New,
                    Some(name.to_string_lossy().into()),
                    cx,
                ),
                // Drive root: open it directly.
                _ => self.navigate(path, NavKind::New, cx),
            },
            AppEvent::Io(event) => self.handle_io(event, cx),
            AppEvent::CloudScan {
                dir,
                version,
                rows,
                scan,
            } => self.handle_cloud_scan(dir, version, rows, scan, cx),
            AppEvent::CloudFolderHint(dir) => self.cloud_folder_hint(&dir),
            AppEvent::CloudPinned(paths) => self.cloud_pinned(&paths),
            AppEvent::CloudItems {
                dir,
                visit,
                checked,
                states,
            } => self.handle_cloud_items(&dir, visit, &checked, states, cx),
            AppEvent::CloudRechecked {
                dir,
                generation,
                version,
                changed,
                counts,
            } => {
                let recheck = cloud::Rechecked {
                    generation,
                    version,
                    changed,
                    counts,
                };
                self.cloud_rechecked(&dir, recheck, cx);
            }
            AppEvent::ShellSelected { dir, names } => {
                self.select_in_folder(&dir, names, cx);
            }
            AppEvent::Search(results) => self.handle_search(results, cx),
            AppEvent::SearchPart(part, results) => self.search_part_result(part, results, cx),
            AppEvent::ClipboardSet {
                result,
                cut,
                count,
                parent,
                names,
            } => self.handle_clipboard_set(result, cut, count, parent, names, cx),
            AppEvent::RecycleListChanged => {
                let shell = std::sync::Arc::clone(&self.services.shell);
                crate::recycle_bin::RecycleCatalog::refresh_if_present(shell, cx);
                crate::recycle_bin::notify_changed(cx);
            }
            AppEvent::OpFinished {
                verb,
                result,
                follow,
            } => self.handle_op_finished(verb, result, *follow, cx),
            AppEvent::ConflictAsk(ask) => self.handle_conflict_ask(ask, cx),
            AppEvent::BinAsk(ask) => self.handle_bin_ask(ask, cx),
            AppEvent::Notice(Ok(msg)) => {
                self.notice.text = Some(msg);
                cx.notify();
            }
            AppEvent::Notice(Err(msg)) => {
                self.error = Some(msg);
                cx.notify();
            }
            AppEvent::ExtractProgress { job, progress } => {
                self.handle_extract_progress(job, progress, cx);
            }
            AppEvent::FolderSize {
                job,
                name,
                size,
                ticket,
            } => {
                self.handle_folder_size(job, name, size, ticket.as_ref(), cx);
            }
            AppEvent::CompressDone {
                job,
                proof,
                result,
                name,
                dest,
            } => {
                self.handle_compress_done(job, result, name, dest, proof, cx);
            }
            AppEvent::ExtractDone {
                job,
                result,
                folder,
                undo,
            } => {
                self.handle_extract_done(job, result, folder, undo, cx);
            }
            AppEvent::ArchiveJobDropped(job) => self.handle_archive_job_dropped(job, cx),
            event @ (AppEvent::PdfTurn { .. }
            | AppEvent::Preview { .. }
            | AppEvent::PanePdfPage(_)
            | AppEvent::PreviewText { .. }
            | AppEvent::PreviewCreated { .. }
            | AppEvent::PreviewEntry { .. }
            | AppEvent::PreviewMedia { .. }
            | AppEvent::ZoomImage { .. }) => self.preview_result(event, cx),
            AppEvent::PathFolders {
                request,
                dir,
                folders,
            } => self.handle_path_folders(request, &dir, folders, cx),
            AppEvent::ParentIo { column, event } => self.handle_parent_io(column, event, cx),
            AppEvent::LinkTargets { generation, found } => {
                self.handle_link_targets(generation, found, cx);
            }
            AppEvent::ShellMenu(event) => self.handle_shell_menu_event(event, cx),
            AppEvent::Tree { node, rel, event } => self.handle_tree_io(node, &rel, event, cx),
        }
    }

    pub(super) fn handle_io(&mut self, event: IoEvent, cx: &mut Context<Self>) {
        let current = self.dir_service.current_gen();
        match event {
            IoEvent::PrintServer { generation, path } if generation == current => {
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.kind != NavKind::Refresh && p.path == path)
                {
                    let shell = Arc::clone(&self.services.shell);
                    let tx = self.events_tx.clone();
                    // Retire this generation before the accompanying empty listing
                    // can commit. Reuse the existing cancelled navigation path.
                    self.finish_folder_shortcut(generation, path.clone(), None, cx);
                    if self.dir_service.current_gen() == generation {
                        self.dir_service.cancel();
                    }
                    spawn_thread("print-server", move || {
                        shell.hand_drive_to_explorer(&path);
                        if let Err(error) = shell.reveal_in_explorer(&path, false) {
                            let _ = tx.send(AppEvent::OpenFailed { path, error });
                        }
                    });
                }
            }
            IoEvent::Listing {
                generation,
                path,
                entries,
                sorted_by,
                complete,
                hidden_count,
                timing,
                cached,
            } if generation == current => {
                if let Some(pending) = self.pending.take_if(|p| p.generation == generation) {
                    let folder_view = pending.folder_view;
                    let kind = pending.kind;
                    let stepped = self.commit_navigation(pending, &path, sorted_by);
                    self.folder_view_on_commit(folder_view, cx);
                    cx.emit(ExplorerEvent::Navigated {
                        path: path.clone(),
                        stepped,
                        kind,
                    });
                }
                let Some(model) = self.model.as_mut().filter(|m| m.generation == generation) else {
                    return;
                };
                let outcome = model.set_snapshot(entries, sorted_by, complete);
                self.hidden_count = hidden_count;
                self.showing_cached = cached;
                if complete {
                    self.refresh_landed(generation, cx);
                    self.last_timing = Some(timing);
                    if self.metrics.first_listing.is_none() {
                        if self.metrics.first_frame.is_some()
                            && self.metrics.timed_listing != Some(generation)
                        {
                            self.metrics.clock = StartClock::Untimed;
                        }
                        self.metrics.listing_ready = true;
                        self.metrics.listed.get_or_insert_with(Instant::now);
                    }
                    // Full content replaced: drop selections that no longer exist (nested tree
                    // rows included, so the whole list).
                    if let Some(view) = self.view() {
                        // A selection that came with the navigation may name entries in another
                        // case (#7): take their spelling before dropping what isn't there.
                        if self.scroll_to_cursor.is_some() {
                            self.selection.adopt_case(&view);
                        }
                        self.selection.retain_existing(&view);
                    }
                }
                if outcome == DeltaOutcome::NeedsRescan {
                    self.reload(cx);
                    return;
                }
                self.after_content_change(cx);
            }
            IoEvent::ListFailed {
                generation,
                path,
                error,
                kind,
            } if generation == current => {
                self.resolve_list_failure(generation, path, error, kind, cx);
            }
            IoEvent::Delta { generation, delta } if generation == current => {
                self.folder_contents_changed(cx);
                self.look_folder_upserts(&delta.upserts);
                self.apply_folder_delta(generation, delta, cx);
            }
            IoEvent::IsFile { generation, path } if generation == current => {
                self.arrived_at_file(path, cx);
            }
            IoEvent::FolderShortcut { generation, path } if generation == current => {
                self.arrived_at_folder_shortcut(generation, path);
            }
            IoEvent::NeedsRescan { generation } if generation == current => {
                self.folder_contents_changed(cx);
                self.reload(cx);
                self.watcher_rescan = Some(self.dir_service.current_gen());
            }
            // Stale results are dropped.
            _ => {}
        }
    }

    /// Changes reported by the watcher of the folder shown.
    pub(super) fn apply_folder_delta(
        &mut self,
        generation: Gen,
        mut delta: iris_core::Delta,
        cx: &mut Context<Self>,
    ) {
        if self
            .model
            .as_ref()
            .is_some_and(|m| m.generation == generation && self.folder_sizes.of(&m.path))
        {
            self.forget_removed_sizes(&delta, cx);
        }
        self.keep_localized_names(&mut delta);
        let back = self.selection_coming_back(&delta);
        // A merge is running: this one follows it, in order.
        if let Some(merge) = self
            .delta_merge
            .as_mut()
            .filter(|m| m.generation == generation)
        {
            merge.backlog.push(delta);
            return;
        }
        // With folders expanded, rows above the screen may come and go: keep the view.
        let anchor = self.scroll_anchor(None);
        let Some(model) = self.model.as_mut().filter(|m| m.generation == generation) else {
            return;
        };
        if model.delta_too_big(&delta) {
            self.merge_in_background(generation, delta, cx);
            return;
        }
        let removed = delta.removed.clone();
        if model.apply_delta(delta) == DeltaOutcome::NeedsRescan {
            self.reload(cx);
            return;
        }
        self.note_vanished_selection(&removed);
        self.selection.remove_names(&removed);
        self.after_content_change(cx);
        self.reselect_returned(back);
        self.restore_scroll_anchor(anchor);
    }

    /// The selected item named in `delta`'s upserts after it was deleted a moment ago (Word saves
    /// that way, and a slow disk can split it across two batches).
    fn selection_coming_back(&mut self, delta: &iris_core::Delta) -> Option<Arc<str>> {
        let (name, at) = self.vanished_selection.as_ref()?;
        if at.elapsed() > Duration::from_secs(2) {
            self.vanished_selection = None;
            return None;
        }
        if !delta.upserts.iter().any(|e| e.name == *name) {
            return None;
        }
        self.vanished_selection.take().map(|(name, _)| name)
    }

    /// Remembers the sole selected item when `removed` takes it out of the list.
    fn note_vanished_selection(&mut self, removed: &[Arc<str>]) {
        if self.search.mode || self.selection.len() != 1 {
            return;
        }
        if let Some(name) = self.selection.names().next()
            && removed.contains(name)
        {
            self.vanished_selection = Some((Arc::clone(name), Instant::now()));
        }
    }

    /// Selects `back` again (see [`Self::selection_coming_back`]), unless the user picked
    /// something else meanwhile.
    fn reselect_returned(&mut self, back: Option<Arc<str>>) {
        let Some(name) = back else { return };
        if !self.selection.is_empty() {
            return;
        }
        let Some(view) = self.view() else { return };
        if let Some(ix) = view.iter().position(|e| e.name == name) {
            self.selection.select_only(&view, ix);
            self.cursor = Some(ix);
        }
    }

    /// A large folder got more changes than the UI thread applies in a frame: merge them into a
    /// copy of the list on the background executor (one pass, O(n + k log k)) and swap it in,
    /// instead of listing the whole folder again. Changes arriving meanwhile wait their turn.
    fn merge_in_background(
        &mut self,
        generation: Gen,
        delta: iris_core::Delta,
        cx: &mut Context<Self>,
    ) {
        let Some(model) = self.model.as_ref().filter(|m| m.generation == generation) else {
            return;
        };
        let entries = Arc::clone(&model.entries);
        let (spec, version) = (model.sorted_by, model.version);
        let removed = delta.removed.clone();
        let task = cx.spawn(async move |this, cx| {
            let merged = cx
                .background_executor()
                .spawn(async move { iris_core::model::merged(&entries, &delta, spec) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.finish_merge(generation, version, merged, &removed, cx);
            });
        });
        self.delta_merge = Some(DeltaMerge {
            generation,
            backlog: Vec::new(),
            _task: task,
        });
    }

    fn finish_merge(
        &mut self,
        generation: Gen,
        version: u64,
        merged: Vec<Entry>,
        removed: &[Arc<str>],
        cx: &mut Context<Self>,
    ) {
        let Some(merge) = self.delta_merge.take_if(|m| m.generation == generation) else {
            return;
        };
        let anchor = self.scroll_anchor(None);
        let Some(model) = self.model.as_mut().filter(|m| m.generation == generation) else {
            return;
        };
        // The list changed meanwhile (a re-sort finished): list it again, as before.
        if !model.replace_merged(version, merged) {
            self.reload(cx);
            return;
        }
        self.selection.remove_names(removed);
        self.after_content_change(cx);
        self.restore_scroll_anchor(anchor);
        for delta in merge.backlog {
            self.apply_folder_delta(generation, delta, cx);
        }
    }

    fn resolve_list_failure(
        &mut self,
        generation: Gen,
        path: PathBuf,
        error: String,
        kind: FailKind,
        cx: &mut Context<Self>,
    ) {
        if !matches!(kind, FailKind::AccessDenied | FailKind::Other)
            || !path.is_absolute()
            || path
                .ancestors()
                .last()
                .and_then(crate::place_names::drive_letter)
                .is_none()
        {
            self.list_failed(path, error, kind, cx);
            return;
        }
        let shell = Arc::clone(&self.services.shell);
        let probe = path.clone();
        let fs = Arc::clone(&self.services.fs);
        let refreshing = self.watcher_rescan == Some(generation)
            && kind == FailKind::Other
            && self.current_path() == Some(path.as_path())
            && self
                .pending
                .as_ref()
                .is_none_or(|p| p.kind == NavKind::Refresh);
        let (tx, rx) = flume::bounded(1);
        spawn_thread("bitlocker-status", move || {
            let locked = shell.bitlocker_locked(&probe);
            // Only leave an existing view after a confirmed disappearance.
            // Failure to read a directory (permissions, offline files) is not evidence.
            let parent = if refreshing
                && !locked
                && probe.parent().is_some()
                && !iris_core::path::is_unc(&probe)
                && shell
                    .net_probe()
                    .is_none_or(|net| net.unc(&probe).is_none())
            {
                first_existing_parent(&*fs, &probe)
            } else {
                None
            };
            let _ = tx.send((locked, parent));
        });
        cx.spawn(async move |this, cx| {
            let (locked, parent) = rx.recv_async().await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if this.dir_service.current_gen() == generation {
                    if let Some(parent) = parent {
                        this.navigate(parent, NavKind::New, cx);
                        return;
                    }
                    let kind = if locked {
                        FailKind::BitLockerLocked
                    } else {
                        kind
                    };
                    this.list_failed(path, error, kind, cx);
                }
            });
        })
        .detach();
    }

    /// The folder asked for can't be listed: stay put and say why (or show the error page).
    fn list_failed(
        &mut self,
        path: PathBuf,
        error: String,
        kind: FailKind,
        cx: &mut Context<Self>,
    ) {
        if kind == FailKind::Offline
            && self.places.iter().any(|place| {
                matches!(
                    place.kind,
                    crate::shell::PlaceKind::Drive { remote: true, .. }
                ) && path.starts_with(&place.path)
            })
        {
            self.reload_places();
        }
        self.refresh_failed();
        let failed_nav = self.pending.take();
        // A fresh root has no previous directory to fall back to on failure.
        if failed_nav.as_ref().is_some_and(|p| p.fresh)
            && let Some(old) = self.model.take()
        {
            iris_core::model::free_aside(old.entries);
            self.selection = Selection::default();
            self.cursor = None;
            self.tree_clear();
        }
        let unlock = (kind == FailKind::BitLockerLocked).then(|| BitLockerRequest {
            path: path.clone(),
            kind: failed_nav.as_ref().map_or(NavKind::Refresh, |nav| nav.kind),
            select: failed_nav
                .as_ref()
                .map_or_else(Vec::new, |nav| nav.select.clone()),
        });
        let restore = failed_nav
            .as_ref()
            .is_some_and(|p| p.kind != NavKind::Refresh);
        // Prompt on navigation, never on the background refresh that restores the old folder.
        let prompt = kind == FailKind::NeedsLogin && (restore || self.model.is_none());
        if let Some(pending) = failed_nav {
            // Staying put: the folder still on screen gets its own view back
            self.folder_view_on_fail(pending.folder_view, cx);
        }
        self.show_loading = false;
        self.loading_task = None;
        if self.model.is_none() {
            // Nothing to go back to: the list shows an error page and the path bar keeps
            // this location.
            self.failed = Some(FailedNav {
                path: path.clone(),
                reason: error,
            });
        } else if kind == FailKind::BitLockerLocked || prompt {
            self.error = None;
        } else if kind == FailKind::Offline {
            // The reason names the server already; with the path in front as well, the toast
            // runs past its four lines and gets cut off.
            self.error = Some(error);
        } else {
            self.error =
                Some(t!("error.open_failed", name = short_path(&path), error = error).into_owned());
        }
        self.error_action = match kind {
            FailKind::Offline => Some(ErrorAction::Retry(path.clone())),
            FailKind::NeedsLogin if prompt && self.model.is_some() => None,
            FailKind::NeedsLogin => Some(ErrorAction::Login(path.clone())),
            FailKind::Other | FailKind::AccessDenied | FailKind::BitLockerLocked => None,
        };
        let offline = kind == FailKind::Offline;
        if offline && let Some(failed) = self.failed.as_mut() {
            failed.reason.push_str(&t!("error.auto_retry"));
        } else if offline && let Some(error) = self.error.as_mut() {
            error.push_str(&t!("error.auto_retry"));
        }
        if restore
            && self.model.is_some()
            && let Some(page) = self.page
        {
            cx.emit(ExplorerEvent::PageBack(page));
        }
        if path.parent().is_none() && iris_core::watches::volume_key(&path).is_some() {
            crate::drive_check::check(&self.services.shell, cx);
        }
        // Navigation failed: relist the previous folder to restore watching (the old
        // watcher stopped when
        // the generation changed).
        if restore && let Some(back) = self.current_path().map(Path::to_path_buf) {
            self.navigate(back, NavKind::Refresh, cx);
        }
        if prompt {
            cx.emit(ExplorerEvent::NetLogin(path));
        } else if offline {
            // Reopen automatically when the server comes back (e.g. VPN connects).
            self.schedule_auto_retry(path, cx);
        }
        if let Some(request) = unlock {
            self.show_locked_drive(request, cx);
        }
        cx.notify();
    }

    /// The location opened was a file (a full path typed or pasted in the path bar, a command line
    /// argument...): open it with its default app and show its folder with it selected, like
    /// Explorer.
    fn arrived_at_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let pending = self.pending.take();
        let kind = pending.as_ref().map_or(NavKind::New, |p| p.kind);
        if let Some(pending) = pending {
            self.folder_view_on_fail(pending.folder_view, cx);
        }
        self.show_loading = false;
        self.loading_task = None;
        // A refresh of a folder that has since become a file only shows the folder around it.
        let kind = if kind == NavKind::Refresh {
            NavKind::New
        } else {
            self.open_file(path.clone(), cx);
            kind
        };
        match (iris_core::path::parent(&path), path.file_name()) {
            (Some(parent), Some(name)) => {
                let name: Arc<str> = name.to_string_lossy().into();
                self.navigate_selecting(parent, kind, Some(name), cx);
            }
            // No folder to show (can't happen for a file); restore watching the current one.
            _ => {
                if let Some(back) = self.current_path().map(Path::to_path_buf) {
                    self.navigate(back, NavKind::Refresh, cx);
                }
            }
        }
        cx.notify();
    }

    /// The folder navigated to is a Windows folder shortcut (`desktop.ini` + `target.lnk`):
    /// resolve `target.lnk` in the background and open its target, or hand non-filesystem targets
    /// (e.g. `ftp://`, `http://`) to the shell.
    fn arrived_at_folder_shortcut(&self, generation: iris_core::service::Gen, path: PathBuf) {
        let fs = Arc::clone(&self.services.fs);
        let shell = Arc::clone(&self.services.shell);
        let tx = self.events_tx.clone();
        spawn_thread("folder-shortcut", move || {
            let mut visited = std::collections::HashSet::new();
            let mut current = path.clone();
            let target = loop {
                if !visited.insert(iris_core::path::key(&current)) || visited.len() > 32 {
                    break Some(path.clone());
                }
                let lnk = current.join("target.lnk");
                let Some((target, is_dir)) = shell.shortcut_target(&lnk) else {
                    if let Err(error) = shell.open(&lnk, None) {
                        let _ = tx.send(AppEvent::OpenFailed { path: lnk, error });
                    }
                    break None;
                };
                if !is_dir
                    || !fs
                        .read(&target.join("desktop.ini"), 64 * 1024)
                        .is_ok_and(|bytes| {
                            iris_core::folder_shortcut::is_folder_shortcut_bytes(&bytes)
                        })
                    || fs.stat(&target.join("target.lnk")).is_err()
                {
                    break Some(target);
                }
                current = target;
            };
            let _ = tx.send(AppEvent::FolderShortcutResolved(generation, path, target));
        });
    }

    fn finish_folder_shortcut(
        &mut self,
        generation: iris_core::service::Gen,
        path: PathBuf,
        target: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if self.dir_service.current_gen() != generation {
            return;
        }
        if target
            .as_ref()
            .is_some_and(|target| super::same_folder(target, &path))
        {
            let generation = self.dir_service.navigate_unresolved(
                path,
                iris_core::service::ListOptions {
                    sort: self.list_sort(),
                    show_hidden: self.display.show_hidden,
                    watch: true,
                },
            );
            if let Some(pending) = self.pending.as_mut() {
                pending.generation = generation;
            }
            return;
        }
        self.refresh_failed();
        let pending = self.pending.take();
        let restore = pending.as_ref().is_some_and(|p| p.kind != NavKind::Refresh);
        if let Some(pending) = pending {
            self.folder_view_on_fail(pending.folder_view, cx);
        }
        self.show_loading = false;
        self.loading_task = None;
        if let Some(target) = target {
            self.navigate(target, NavKind::New, cx);
        } else if restore && let Some(back) = self.current_path().map(Path::to_path_buf) {
            self.navigate(back, NavKind::Refresh, cx);
        }
        cx.notify();
    }

    pub(super) fn after_content_change(&mut self, cx: &mut Context<Self>) {
        self.tree_prune();
        self.ensure_sorted(cx);
        self.ensure_filtered(cx);
        self.try_reselect_after_delete();
        self.resolve_cursor();
        cx.notify();
    }

    /// Returns whether the history recorded a step (a new folder, not back, forward or refresh).
    fn commit_navigation(&mut self, pending: PendingNav, path: &Path, sorted_by: SortSpec) -> bool {
        self.failed = None;
        let previous = self.model.as_ref().map(|m| m.path.clone());
        // Where the pane was: the page over it, else the folder.
        let from = self.here();
        let to = Location::Folder(path.to_path_buf());
        let stepped = pending.kind == NavKind::New
            && !pending.fresh
            && from.as_ref().is_some_and(|from| *from != to);
        if pending.fresh {
            self.history = History::default();
        } else {
            self.history.commit(pending.kind, from, &to);
            // A folder opened takes the place of the page over the pane. (The first folder
            // listed under a page that opened first, and a refresh, leave it.)
            if pending.kind != NavKind::Refresh && previous.is_some() {
                self.page = None;
            }
        }
        if pending.kind != NavKind::Refresh {
            // Going up selects the folder we came from; "Open file location" selects the given
            // item.
            let mut keep = pending.select;
            if !pending.fresh
                && keep.is_empty()
                && let Some(came_from) = previous
                    .as_deref()
                    .and_then(|prev| child_toward(path, prev))
            {
                keep.push(came_from);
            }
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            // The folder we came from goes to the middle, as in Explorer.
            self.scroll_to_cursor = (!keep.is_empty()).then_some(ScrollStrategy::Center);
            self.selection = Selection::default();
            self.arrival_focus = keep.first().cloned();
            if !keep.is_empty() {
                let first = Arc::clone(&keep[0]);
                self.selection.select_names(keep);
                self.selection.set_cursor_name(Some(first));
            }
            self.cursor = None;
            self.tree_clear();
        } else if !pending.select.is_empty() {
            // A "Show in folder" came while the refresh was listing: it asked to select these
            // once they're shown, so they are, over the selection a refresh keeps.
            let keep = pending.select;
            let first = Arc::clone(&keep[0]);
            self.scroll_to_cursor = Some(ScrollStrategy::Center);
            self.selection = Selection::default();
            self.selection.select_names(keep);
            self.selection.set_cursor_name(Some(first));
            self.cursor = None;
        }
        // Otherwise a refresh keeps the selection.
        let arrived = DirModel::new(path.to_path_buf(), pending.generation, sorted_by);
        if let Some(left) = self.model.replace(arrived) {
            iris_core::model::free_aside(left.entries);
        }
        self.filter.result = None;
        self.show_loading = false;
        self.loading_task = None;
        stepped
    }

    /// Restores the cursor by name after the contents or filter change.
    pub(super) fn resolve_cursor(&mut self) {
        let Some(view) = self.view() else {
            self.cursor = None;
            return;
        };
        self.cursor = self.selection.cursor_index(&view, self.cursor);
        // Still placing a selection that came with a navigation: its names may come from a path in
        // another case than the folder's entries (#7).
        if self.cursor.is_none()
            && self.scroll_to_cursor.is_some()
            && self.selection.adopt_case(&view)
        {
            self.cursor = self.selection.cursor_index(&view, None);
        }
        if let Some(strategy) = self.scroll_to_cursor
            && let Some(ix) = self.cursor
        {
            self.scroll_to_index(ix, strategy);
            self.scroll_to_cursor = None;
        }
    }
}

/// The item in `dir` on the way to `inner`: going up or back to any ancestor selects the folder
/// you came from, as in File Explorer (#7). Paths compare ignoring case, like Windows does.
fn child_toward(dir: &Path, inner: &Path) -> Option<Arc<str>> {
    if inner.parent() == Some(dir) {
        return inner
            .file_name()
            .map(|n| Arc::from(n.to_string_lossy().as_ref()));
    }
    if !iris_core::path::is_within(inner, dir) || iris_core::path::same(inner, dir) {
        return None;
    }
    // By names rather than text: `inner` may be spelled unlike `dir` (`/`, `\\?\`), and the
    // prefix (drive, share) is no name.
    let depth = dir
        .components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .count();
    inner
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(name) => Some(name),
            _ => None,
        })
        .nth(depth)
        .map(|name| Arc::from(name.to_string_lossy().as_ref()))
}

/// A watcher failed to refresh its own directory. Stop at the first
/// ambiguous result, including access denied, so we never skip a real folder.
fn first_existing_parent(fs: &dyn iris_core::Fs, path: &Path) -> Option<PathBuf> {
    for dir in path.ancestors() {
        match fs.read_dir(dir) {
            Ok(_) => return (dir != path).then(|| dir.to_path_buf()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    None
}
