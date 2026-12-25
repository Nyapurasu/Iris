//! Local tag catalog. Only visible entries consult the sparse map. Neither
//! enumeration nor painting touches metadata streams or the profile file.
use gpui::{App, BorrowAppContext as _, Global};
use iris_core::{
    path::key,
    tags::{self, Before, Line, Tag, TagId, TagItems},
};
use parking_lot::Mutex;
use std::{
    io::Write as _,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Default)]
pub(crate) struct Tags {
    pub list: Vec<Tag>,
    pub items: TagItems,
    undo: Option<Before>,
    path: Option<PathBuf>,
    queue: Arc<Mutex<Queue>>,
    pub(crate) warning: std::cell::Cell<bool>,
}
impl Global for Tags {}
#[derive(Default)]
struct Queue {
    writing: bool,
    pending: std::collections::VecDeque<Line>,
    error: Option<flume::Sender<()>>,
}

fn read(path: &Path) -> std::io::Result<Tags> {
    let (data, unfinished) = match crate::profile_io::read_with_retry(path, || {
        let file = std::fs::File::open(path)?;
        TagItems::read_from(std::io::BufReader::new(file))
    }) {
        Ok(result) => result,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (tags::Read::default(), false),
        Err(e) => return Err(e),
    };
    if data.unread != 0 || !data.unknown.is_empty() {
        return Err(std::io::Error::other("unrecognized tag records"));
    }
    if data.torn || data.mostly_old() || unfinished {
        let tmp = path.with_extension("tmp");
        let file = std::fs::File::create(&tmp)?;
        data.items
            .write_to(&data.tags, &data.caught_up, std::io::BufWriter::new(&file))?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(tmp, path)?;
    }
    Ok(Tags {
        list: data.tags,
        items: data.items,
        path: Some(path.to_owned()),
        ..Default::default()
    })
}

fn append(path: &Path, lines: &[Line]) -> std::io::Result<()> {
    use std::io::Seek as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    out.try_lock().map_err(std::io::Error::from)?;
    let start = out.seek(std::io::SeekFrom::End(0))?;
    let result = (|| {
        let mut writer = std::io::BufWriter::new(&out);
        for line in lines {
            line.write_to(&mut writer)?;
        }
        writer.flush()?;
        out.sync_data()
    })();
    if result.is_err() {
        out.set_len(start)?;
    }
    result
}

fn drain(path: &Path, queue: &Mutex<Queue>) {
    loop {
        let batch: Vec<_> = {
            let mut q = queue.lock();
            if q.pending.is_empty() {
                q.writing = false;
                return;
            }
            let count = q.pending.len().min(4096);
            q.pending.drain(..count).collect()
        };
        let mut delays = [30, 120, 350].into_iter();
        while let Err(e) = append(path, &batch) {
            if let Some(ms) = delays.next() {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                continue;
            }
            log::warn!("cannot save tags: {e}");
            let mut q = queue.lock();
            for line in batch.into_iter().rev() {
                q.pending.push_front(line);
            }
            q.writing = false;
            let error = q.error.clone();
            drop(q);
            if let Some(tx) = error {
                let _ = tx.try_send(());
            }
            return;
        }
    }
}

fn schedule(path: PathBuf, queue: Arc<Mutex<Queue>>, lines: Vec<Line>) {
    {
        let mut q = queue.lock();
        q.pending.extend(lines);
        if q.writing || q.pending.is_empty() {
            return;
        }
        q.writing = true;
    }
    crate::explorer::spawn_thread("tags-save", move || drain(&path, &queue));
}

pub(crate) fn init(memory_only: bool, cx: &mut App) {
    let Some(path) = crate::paths::roaming_file("tags.jsonl").filter(|_| !memory_only) else {
        cx.set_global(Tags::default());
        return;
    };
    let (tx, rx) = flume::bounded(1);
    crate::explorer::spawn_thread("tags-load", move || {
        let _ = tx.send(read(&path));
    });
    cx.spawn(async move |cx| match rx.recv_async().await {
        Ok(Ok(store)) => cx.update(|cx| {
            let (tx, errors) = flume::bounded(1);
            store.queue.lock().error = Some(tx);
            let queue = Arc::clone(&store.queue);
            cx.set_global(store);
            cx.on_app_quit(move |cx| {
                if let Some(path) = cx.global::<Tags>().path.clone() {
                    schedule(path, Arc::clone(&queue), Vec::new());
                }
                let queue = Arc::clone(&queue);
                let executor = cx.background_executor().clone();
                async move {
                    while queue.lock().writing {
                        executor.timer(std::time::Duration::from_millis(10)).await;
                    }
                }
            })
            .detach();
            cx.spawn(async move |cx| {
                while errors.recv_async().await.is_ok() {
                    cx.update(|cx| {
                        cx.global::<Tags>().warning.set(true);
                        cx.refresh_windows();
                    });
                }
            })
            .detach();
            cx.refresh_windows();
        }),
        Ok(Err(e)) => log::warn!("cannot load tags: {e}"),
        Err(_) => {}
    })
    .detach();
}

impl Tags {
    pub(crate) fn can_undo(&self) -> bool {
        self.undo.is_some()
    }
    pub(crate) fn color(tag: &Tag) -> u32 {
        if let tags::TagColor::Custom(rgb) = tag.color {
            return rgb;
        }
        let i = tags::TagColor::SET
            .iter()
            .position(|c| *c == tag.color)
            .unwrap_or_default();
        [
            0xe56360, 0xee9942, 0xe6c443, 0x48b769, 0x39caba, 0x5397e7, 0x9869e0, 0x909090,
        ][i]
    }
    fn save(&mut self, tag: Option<Tag>) {
        let mut lines = self.items.take_lines();
        if let Some(tag) = tag {
            lines.push(Line::Tag { tag });
        }
        let Some(path) = self.path.clone() else {
            return;
        };
        schedule(path, Arc::clone(&self.queue), lines);
    }

    pub(crate) fn add(&mut self, name: &str) {
        let name = tags::clean_name(name);
        if name.is_empty() || tags::named(&self.list, &name).is_some() {
            return;
        }
        let Some(id) = self
            .list
            .iter()
            .map(|t| t.id.0)
            .max()
            .unwrap_or_default()
            .checked_add(1)
        else {
            return;
        };
        let tag = Tag {
            id: TagId(id),
            name,
            color: tags::next_color(&self.list),
        };
        self.list.push(tag.clone());
        self.save(Some(tag));
    }
    pub(crate) fn toggle(&mut self, targets: &[(PathBuf, bool)], id: TagId) {
        if !self.list.iter().any(|tag| tag.id == id) {
            return;
        }
        let on = targets
            .iter()
            .any(|(p, _)| !self.items.of(&key(p)).contains(&id));
        let before = self
            .items
            .set(targets.iter().map(|(p, _)| p.as_path()), id, on);
        if !before.is_empty() {
            self.undo = Some(before);
            self.save(None);
        }
    }
    // Resolve identities only after a tag edit or a move. No per-row file opens.
    pub(crate) fn identify(paths: Vec<PathBuf>, cx: &mut App) {
        if paths.is_empty() || cx.try_global::<Self>().is_none_or(|s| s.path.is_none()) {
            return;
        }
        let (tx, rx) = flume::bounded(1);
        crate::explorer::spawn_thread("tag-identity", move || {
            let mut ids = Vec::new();
            for path in paths {
                if !iris_core::remote::is_remote(&path)
                    && !iris_core::fs::is_network_path(&path)
                    && let Some(id) = crate::platform::sys::tag_identity(&path)
                {
                    ids.push((path, id));
                }
            }
            let _ = tx.send(ids);
        });
        cx.spawn(async move |cx| {
            if let Ok(ids) = rx.recv_async().await
                && !ids.is_empty()
            {
                cx.update(|cx| {
                    cx.update_global::<Self, _>(|s, _| {
                        for (path, id) in ids {
                            s.items.numbered(&path, id);
                        }
                        s.save(None);
                    });
                });
            }
        })
        .detach();
    }
    pub(crate) fn undo(&mut self) {
        if let Some(before) = self.undo.take() {
            self.items.undo(&before);
            self.save(None);
        }
    }
    pub(crate) fn moved(pairs: &[(PathBuf, PathBuf)], cx: &mut App) {
        if cx
            .try_global::<Self>()
            .is_none_or(|s| s.items.is_empty() && s.undo.is_none())
        {
            return;
        }
        let changed = cx.update_global::<Self, _>(|s, _| {
            if s.undo.as_ref().is_some_and(|b| {
                b.paths()
                    .any(|p| pairs.iter().any(|(from, _)| p.starts_with(from)))
            }) {
                s.undo = None;
            }
            let changed = s.items.moved(pairs);
            s.save(None);
            changed
        });
        Self::identify(changed, cx);
    }
}

type Stamp = (iris_core::Gen, u64, u64, u64);
#[derive(Default)]
pub(crate) struct VisibleChecks {
    seen: Option<Stamp>,
    checked: std::collections::HashSet<Arc<str>>,
    task: Option<gpui::Task<()>>,
}

impl VisibleChecks {
    pub(crate) fn check<'a>(
        &mut self,
        stamp: Stamp,
        dir: &Path,
        entries: impl Iterator<Item = &'a iris_core::Entry>,
        cx: &mut gpui::Context<crate::explorer::Explorer>,
    ) {
        if self.seen != Some(stamp) {
            self.seen = Some(stamp);
            self.checked.clear();
            self.task = None;
        }
        if self.task.is_some() {
            return;
        }
        let tags = cx.global::<Tags>();
        let mut work = Vec::new();
        for entry in entries {
            if entry.is_cloud_placeholder() || self.checked.contains(&entry.name) {
                continue;
            }
            let path = dir.join(&*entry.name);
            let Some(item) = tags.items.get(&key(&path)) else {
                continue;
            };
            if let Some(expected) = item.file {
                work.push((path, expected, item.gone));
                if self.checked.len() >= 1024 {
                    self.checked.clear();
                }
                self.checked.insert(Arc::clone(&entry.name));
                if work.len() == 32 {
                    break;
                }
            }
        }
        if work.is_empty() {
            return;
        }
        let (tx, rx) = flume::bounded(1);
        crate::explorer::spawn_thread("tag-check", move || {
            let mut changes = Vec::new();
            for (path, expected, gone) in work {
                if tx.is_disconnected() {
                    return;
                }
                if !iris_core::remote::is_remote(&path)
                    && !iris_core::fs::is_network_path(&path)
                    && let Some(actual) = crate::platform::sys::tag_identity(&path)
                    && (actual != expected) != gone
                {
                    changes.push((path, expected, !gone));
                }
            }
            let _ = tx.send(changes);
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let changes = rx.recv_async().await.unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                view.tag_checks.task = None;
                if !changes.is_empty()
                    && view
                        .model
                        .as_ref()
                        .is_some_and(|m| (m.generation, m.version) == (stamp.0, stamp.1))
                {
                    cx.update_global::<Tags, _>(|s, _| {
                        if s.items.revision() != stamp.3 {
                            return;
                        }
                        for (path, expected, gone) in changes {
                            if s.items
                                .get(&key(&path))
                                .is_some_and(|i| i.file == Some(expected))
                            {
                                s.items.set_gone(&path, gone);
                            }
                        }
                        s.save(None);
                    });
                }
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_batch_is_kept_before_later_edits() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("tags.jsonl");
        std::fs::create_dir(&at).unwrap();
        let mut tags = Tags::default();
        tags.add("Test");
        let tag = tags.list[0].clone();
        let queue = Mutex::new(Queue::default());
        queue
            .lock()
            .pending
            .push_back(Line::Tag { tag: tag.clone() });
        drain(&at, &queue);
        assert_eq!(queue.lock().pending.len(), 1);
        std::fs::remove_dir(&at).unwrap();
        let path = dir.path().join("doc");
        tags.items.set([path.as_path()], tag.id, true);
        queue.lock().pending.extend(tags.items.take_lines());
        drain(&at, &queue);
        let reloaded = read(&at).unwrap();
        assert!(queue.lock().pending.is_empty());
        assert_eq!(reloaded.list.len(), 1);
        assert_eq!(reloaded.items.of(&key(&path)), &[tag.id]);
    }

    #[test]
    fn compact_preserves_valid_records_before_a_torn_tail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tags.jsonl");
        let mut tags = Tags::default();
        tags.add("Review");
        let tag = tags.list[0].clone();
        append(&path, &[Line::Tag { tag }]).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{")
            .unwrap();
        assert_eq!(read(&path).unwrap().list.len(), 1);
        assert!(std::fs::read(&path).unwrap().ends_with(b"\n"));
    }
}
