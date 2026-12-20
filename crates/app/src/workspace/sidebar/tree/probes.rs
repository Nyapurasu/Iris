//! Resolve the expander for rows actually painted inside the sidebar clip.
//! The parent listing never has to enumerate its children in turn.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Context, IntoElement, Styled as _, canvas};

use super::{Hiding, SettingsStore, Sidebar};

const BATCH: usize = 12;
const CAP: usize = 2048;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Hint {
    Branch,
    Empty,
    Unavailable,
}

#[derive(Default)]
pub(super) struct Probes {
    pub(super) hints: HashMap<PathBuf, Hint>,
    visible: Rc<RefCell<Vec<PathBuf>>>,
    running: Option<Arc<AtomicBool>>,
}

impl Probes {
    pub(super) fn cancel(&self) {
        if let Some(token) = &self.running {
            token.store(true, Ordering::Relaxed);
        }
        self.visible.borrow_mut().clear();
    }

    pub(super) fn remember(&mut self, path: PathBuf, hint: Hint) {
        if self.hints.len() >= CAP {
            self.hints.clear();
        }
        self.hints.insert(path, hint);
    }

    pub(super) fn renamed(&mut self, from: &Path, now: impl Fn(&Path) -> Option<PathBuf>) {
        self.cancel();
        let moved: Vec<_> = self
            .hints
            .iter()
            .filter_map(|(p, h)| Some((now(p)?, *h)))
            .collect();
        self.hints.retain(|p, _| !p.starts_with(from));
        self.hints.extend(moved);
    }

    pub(super) fn marker(&self, path: Rc<Path>, cx: &Context<Sidebar>) -> impl IntoElement + use<> {
        let sidebar = cx.weak_entity();
        let visible = Rc::clone(&self.visible);
        let busy = self.running.is_some();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                if busy || !window.content_mask().bounds.intersects(&bounds) {
                    return;
                }
                let mut paths = visible.borrow_mut();
                if paths.len() >= BATCH || paths.iter().any(|p| p == path.as_ref()) {
                    return;
                }
                if paths.is_empty() {
                    cx.defer(move |cx| {
                        let _ = sidebar.update(cx, Sidebar::probe_visible);
                    });
                }
                paths.push(path.to_path_buf());
            },
        )
        .size_full()
    }
}

impl Drop for Probes {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn inspect(fs: &dyn iris_core::Fs, dir: &Path, hiding: Hiding, cancel: &AtomicBool) -> Hint {
    let mut found = false;
    let complete = fs.scan_folders(dir, &mut |item| {
        found = item.is_some_and(|entry| !hiding.conceals(&entry));
        !found && !cancel.load(Ordering::Relaxed)
    });
    if found {
        Hint::Branch
    } else if complete.is_err() || cancel.load(Ordering::Relaxed) {
        Hint::Unavailable
    } else {
        Hint::Empty
    }
}

impl Sidebar {
    fn probe_visible(&mut self, cx: &mut Context<Self>) {
        let probes = &mut self.tree.probes;
        let paths = probes.visible.take();
        if paths.is_empty() || probes.running.is_some() {
            return;
        }
        let Some(view) = &self.props.view else { return };
        let fs = Arc::clone(&view.read(cx).services.fs);
        let hiding = Hiding::of(&SettingsStore::global(cx).read(cx).settings);
        let token = Arc::new(AtomicBool::new(false));
        let cancel = Arc::clone(&token);
        let (tx, rx) = flume::bounded(1);
        let worker = std::thread::Builder::new()
            .name("tree-children".into())
            .spawn(move || {
                crate::platform::sys::lower_io_priority();
                let mut results = Vec::with_capacity(paths.len());
                for path in paths {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let hint = inspect(fs.as_ref(), &path, hiding, &cancel);
                    results.push((path, hint));
                }
                let _ = tx.send(results);
            });
        if worker.is_err() {
            return;
        }
        probes.running = Some(Arc::clone(&token));
        cx.spawn(async move |this, cx| {
            let results = rx.recv_async().await;
            let _ = this.update(cx, |this, cx| {
                let probes = &mut this.tree.probes;
                probes.running = None;
                if !token.load(Ordering::Relaxed)
                    && hiding == Hiding::of(&SettingsStore::global(cx).read(cx).settings)
                    && let Ok(results) = results
                {
                    for (path, hint) in results {
                        probes.remember(path, hint);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
