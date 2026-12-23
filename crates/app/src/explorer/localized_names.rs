//! The localized names of the folders listed (#370), read in the background once a listing is
//! complete: only folders Windows would read a `desktop.ini` for (`localized::may_have_name`),
//! so most folders cost nothing and the list never waits. The names go onto the listing's
//! entries ([`Entry::shown`]), which then sort, filter and jump by them as File Explorer does.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{Context, SharedString};
use iris_core::Entry;

use super::Explorer;

/// Names read for one listing.
#[derive(Default)]
pub(crate) struct LocalizedNames {
    /// The listing they were read for (folder and generation): a refresh reads them again.
    at: Option<(PathBuf, iris_core::Gen)>,
    /// Folder name to the name shown for it.
    names: HashMap<Arc<str>, Arc<str>>,
    // Only breadcrumb names belong here. Children already live in names.
    folders: HashMap<String, Arc<str>>,
    own_read: bool,
}

impl LocalizedNames {
    fn remember(&mut self, path: &Path, shown: Option<Arc<str>>) -> bool {
        let key = iris_core::path::key(path);
        match shown {
            Some(name) => {
                if self.folders.get(&key) == Some(&name) {
                    return false;
                }
                self.folders.insert(key, name);
                true
            }
            None => self.folders.remove(&key).is_some(),
        }
    }

    fn enter(&mut self, path: &Path) {
        // Preserve the child's label while its own desktop.ini is being read.
        let previous = self.at.as_ref().map(|(dir, _)| dir.as_path());
        let inherited = if path.parent() == previous {
            path.file_name()
                .and_then(|leaf| leaf.to_str())
                .and_then(|name| self.names.get(name))
                .cloned()
        } else {
            None
        };
        let key = iris_core::path::key(path);
        self.folders
            .retain(|p, _| iris_core::path::key_within(&key, p));
        if let Some(name) = inherited {
            self.folders.insert(key, name);
        }
        self.names = HashMap::new();
        self.own_read = false;
    }

    pub(crate) fn of(&self, path: &Path) -> Option<&str> {
        if self.folders.is_empty() {
            return None;
        }
        self.folders
            .get(&iris_core::path::key(path))
            .map(AsRef::as_ref)
    }
}

impl Explorer {
    /// Starts reading the localized names of a listing that just completed; once per listing.
    pub(super) fn follow_localized(&mut self, cx: &mut Context<Self>) {
        let Some(model) = self.model.as_ref().filter(|m| m.complete) else {
            return;
        };
        // The usual frame: this listing's names are read already. Compared in place, so a frame
        // copies no path.
        if self
            .localized
            .at
            .as_ref()
            .is_some_and(|(path, generation)| {
                *generation == model.generation && *path == model.path
            })
        {
            return;
        }
        let at = (model.path.clone(), model.generation);
        let same_folder = self.localized.at.as_ref().is_some_and(|(p, _)| *p == at.0);
        if !same_folder {
            self.localized.enter(&at.0);
        }
        self.localized.at = Some(at.clone());
        if iris_core::remote::is_remote(&at.0) {
            self.localized.names.clear();
            return;
        }
        let candidates: Vec<Arc<str>> = model
            .entries
            .iter()
            .filter(|e| e.is_dir_like() && crate::localized::may_have_name(e.attributes))
            .map(|e| Arc::clone(&e.name))
            .collect();
        // The folder itself, once after it is entered (a refresh asks nothing more): its parent
        // may never have been listed, as when it was typed in or restored with the tabs. A known
        // folder has its name already.
        let own = !self.localized.own_read
            && crate::place_names::shown_name(&self.display.place_names, &at.0).is_none();
        // A refresh of the same folder: the names it had stay on meanwhile.
        self.put_localized_names(cx);
        if candidates.is_empty() && !own {
            if !self.localized.names.is_empty() {
                self.localized.names.clear();
                self.put_localized_names(cx);
            }
            return;
        }
        let (tx, rx) = flume::bounded(1);
        let dir = at.0.clone();
        let fs = Arc::clone(&self.services.fs);
        super::spawn_thread("localized-names", move || {
            let mut found = HashMap::new();

            for name in candidates {
                let path = dir.join(&*name);
                if let Some(shown) = crate::localized::read(&*fs, &path) {
                    found.insert(name, Arc::<str>::from(shown));
                }
            }
            let own_label = own.then(|| {
                let leaf = dir.file_name().map(|n| n.to_string_lossy().into_owned());
                crate::localized::read_marked(&*fs, &dir)
                    .filter(|shown| leaf.as_deref() != Some(shown.as_str()))
                    .map(Arc::from)
            });
            let _ = tx.send((found, own_label));
        });
        cx.spawn(async move |this, cx| {
            let Ok((found, own_label)) = rx.recv_async().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.localized.at.as_ref() != Some(&at) {
                    return;
                }
                let mut changed = false;
                if let Some(shown) = own_label {
                    this.localized.own_read = true;
                    changed = this.localized.remember(&at.0, shown);
                }
                if this.localized.names != found {
                    this.localized.names = found;
                    this.put_localized_names(cx);
                }
                if changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Puts the names read onto the listing's entries (and takes them off folders that lost
    /// theirs), as a change to the listing: it sorts them in again.
    fn put_localized_names(&mut self, cx: &mut Context<Self>) {
        let Some(model) = self.model.as_ref() else {
            return;
        };
        let upserts: Vec<Entry> = model
            .entries
            .iter()
            .filter_map(|e| {
                let want = self.localized.names.get(&e.name).cloned();
                (e.shown != want).then(|| e.with_shown(want))
            })
            .collect();
        if upserts.is_empty() {
            return;
        }
        let generation = model.generation;
        self.apply_folder_delta(
            generation,
            iris_core::Delta {
                upserts,
                removed: Vec::new(),
            },
            cx,
        );
        cx.notify();
    }

    /// A change to the listing keeps the localized names of the folders it brings in again.
    pub(super) fn keep_localized_names(&self, delta: &mut iris_core::Delta) {
        if self.localized.names.is_empty()
            || self.localized.at.as_ref().map(|(p, _)| p) != self.model.as_ref().map(|m| &m.path)
        {
            return;
        }
        for entry in &mut delta.upserts {
            let want = self.localized.names.get(&entry.name).cloned();
            if entry.shown != want {
                *entry = entry.with_shown(want);
            }
        }
    }

    /// Renames the folder `name` (named by its desktop.ini) to `shown` as File Explorer does:
    /// its desktop.ini is rewritten, the folder keeps its own name (#370).
    pub(super) fn rename_shown(&mut self, name: Arc<str>, shown: String, cx: &mut Context<Self>) {
        let Some(dir) = self.current_path().map(|p| p.join(&*name)) else {
            return;
        };
        let (tx, rx) = flume::bounded(1);
        let text = shown.clone();
        let folder = dir.clone();
        super::spawn_thread("rename-shown", move || {
            let _ = tx.send(crate::localized::write_name(&dir, &text));
        });
        cx.spawn(async move |this, cx| {
            let Ok(written) = rx.recv_async().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                match written {
                    Ok(()) => {
                        if this.current_path() == Some(folder.as_path()) {
                            this.localized
                                .remember(&folder, Some(Arc::from(shown.as_str())));
                            cx.notify();
                            return;
                        }
                        if this.current_path() != folder.parent() {
                            return;
                        }
                        this.localized.names.insert(name, Arc::from(shown));
                        this.put_localized_names(cx);
                    }
                    Err(e) => {
                        this.error = Some(
                            rust_i18n::t!("props.rename_failed", error = e.to_string())
                                .into_owned(),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The name an item is shown by: a folder's localized name (#370), otherwise its own
    /// (without the extension unless extensions are shown).
    pub(crate) fn shown_name_of(&self, entry: &Entry) -> SharedString {
        match &entry.shown {
            Some(shown) => SharedString::from(shown.to_string()),
            None => super::view::cells::shown_name(entry, self.display.show_extensions),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name read for a folder is found by its place only: another folder of the same name, in
    /// another place, has none; a folder that no longer gives one loses it.
    #[test]
    #[cfg_attr(not(windows), ignore = "written with Windows paths")]
    fn a_name_belongs_to_the_folder_it_was_read_for() {
        let mut names = LocalizedNames::default();
        let here = Path::new(r"E:\Disk\Downloads");
        assert_eq!(names.of(here), None);
        assert!(names.remember(here, Some(Arc::from("Zu Sortieren"))));
        assert!(
            !names.remember(here, Some(Arc::from("Zu Sortieren"))),
            "no change"
        );
        assert_eq!(names.of(here), Some("Zu Sortieren"));
        assert_eq!(
            names.of(Path::new(r"e:\disk\DOWNLOADS")),
            Some("Zu Sortieren")
        );
        assert_eq!(names.of(Path::new(r"C:\Users\me\Downloads")), None);
        assert_eq!(names.of(Path::new(r"E:\Disk")), None);
        assert!(names.remember(here, Some(Arc::from("Eingang"))));
        assert_eq!(names.of(here), Some("Eingang"));
        assert!(names.remember(here, None));
        assert_eq!(names.of(here), None);
        assert!(!names.remember(here, None));
    }

    #[test]
    fn navigation_keeps_only_active_breadcrumb_names() {
        let root = Path::new(r"C:\misc");
        let mut cache = LocalizedNames {
            at: Some((root.to_owned(), 1)),
            ..LocalizedNames::default()
        };
        cache.remember(root, Some(Arc::from("Miscellaneous")));
        for i in 0..4000 {
            cache.names.insert(
                Arc::from(format!("folder-{i}")),
                Arc::from(format!("friendly {i}")),
            );
        }
        let child = root.join("folder-123");
        cache.enter(&child);
        assert!(cache.names.is_empty());
        assert_eq!(cache.of(root), Some("Miscellaneous"));
        assert_eq!(cache.of(&child), Some("friendly 123"));
        assert_eq!(cache.folders.len(), 2);
        cache.enter(Path::new(r"C:\misc2"));
        assert!(cache.folders.is_empty());
    }
}
