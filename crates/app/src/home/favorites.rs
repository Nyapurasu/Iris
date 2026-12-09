//! Explorer Home's file Favorites, with the existing Iris pins as a local fallback.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, AppContext, Context, Entity, Global, Task};
use iris_core::path::same;

use crate::platform::spawn_thread;
use crate::settings::SettingsStore;
use crate::shell::{Shell, ShellError};

struct SharedFavorites(Entity<FileFavorites>);
impl Global for SharedFavorites {}

pub(crate) struct FileFavorites {
    shell: Arc<dyn Shell>,
    native: Vec<PathBuf>,
    refresh: Option<Task<()>>,
    write: Option<Task<()>>,
    pending: VecDeque<(Vec<PathBuf>, bool)>,
}

impl FileFavorites {
    pub(crate) fn global(shell: Arc<dyn Shell>, cx: &mut App) -> Entity<Self> {
        if let Some(favorites) = Self::existing(cx) {
            return favorites;
        }
        let favorites = cx.new(|_| Self {
            shell,
            native: Vec::new(),
            refresh: None,
            write: None,
            pending: VecDeque::new(),
        });
        cx.set_global(SharedFavorites(favorites.clone()));
        favorites.update(cx, Self::refresh);
        favorites
    }

    pub(crate) fn existing(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<SharedFavorites>()
            .map(|favorites| favorites.0.clone())
    }

    pub(super) fn paths(&self, local: &[PathBuf]) -> Vec<PathBuf> {
        let mut paths = self.native.clone();
        for path in local {
            if !contains(&paths, path) {
                paths.push(path.clone());
            }
        }
        paths
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.write.is_some() || self.refresh.is_some() {
            return;
        }
        let shell = Arc::clone(&self.shell);
        let (tx, rx) = flume::bounded(1);
        spawn_thread("home-favorites", move || {
            let _ = tx.send(shell.file_favorites());
        });
        self.refresh = Some(cx.spawn(async move |this, cx| {
            let native = rx.recv_async().await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                this.refresh = None;
                if let Some(native) = native {
                    this.native = native;
                    cx.notify();
                }
            });
        }));
    }

    pub(crate) fn set(&mut self, paths: Vec<PathBuf>, favorite: bool, cx: &mut Context<Self>) {
        if !paths.is_empty() {
            self.pending.push_back((paths, favorite));
            self.write_next(cx);
        }
    }

    fn write_next(&mut self, cx: &mut Context<Self>) {
        if self.write.is_some() {
            return;
        }
        let Some((paths, favorite)) = self.pending.pop_front() else {
            return;
        };
        self.refresh = None;
        let shell = Arc::clone(&self.shell);
        let remembered = self.native.clone();
        let (tx, rx) = flume::bounded(1);
        spawn_thread("change-home-favorites", move || {
            let before = shell.file_favorites().unwrap_or(remembered);
            let results: Vec<_> = paths
                .into_iter()
                .map(|path| {
                    let result = if contains(&before, &path) == favorite {
                        Ok(())
                    } else {
                        shell.set_file_favorite(&path, favorite)
                    };
                    (path, result)
                })
                .collect();
            let _ = tx.send((before, results));
        });
        self.write = Some(cx.spawn(async move |this, cx| {
            let updated = rx.recv_async().await;
            let _ = this.update(cx, |this, cx| {
                this.write = None;
                if let Ok((mut native, results)) = updated {
                    for (path, result) in results {
                        match result {
                            Ok(()) => {
                                native.retain(|entry| !same(entry, &path));
                                if favorite {
                                    native.insert(0, path.clone());
                                }
                                super::set_file_pinned(&path, false, cx);
                            }
                            Err(ShellError::Unsupported) => {
                                super::set_file_pinned(&path, favorite, cx);
                            }
                            Err(error) => log::warn!(
                                "could not change Explorer Favorites for {}: {error}",
                                path.display()
                            ),
                        }
                    }
                    this.native = native;
                    cx.notify();
                }
                this.write_next(cx);
            });
        }));
    }
}

fn contains(paths: &[PathBuf], path: &Path) -> bool {
    paths.iter().any(|entry| same(entry, path))
}

pub(crate) fn is_file_favorite(path: &Path, cx: &mut App) -> bool {
    let settings = SettingsStore::global(cx);
    contains(&settings.read(cx).settings.home_pinned_files, path)
        || FileFavorites::existing(cx)
            .is_some_and(|favorites| contains(&favorites.read(cx).native, path))
}
