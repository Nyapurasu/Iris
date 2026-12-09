//! The Windows Recent list and its visibility setting, shared by Home and Settings.

use std::sync::Arc;

use gpui::{App, AppContext, Context, Entity, Global, Task};

use super::{RECENT_MAX, RecentFile};
use crate::platform::spawn_thread;
use crate::shell::{RecentFilesVisibility, Shell};

struct SharedRecentFiles(Entity<RecentFiles>);
impl Global for SharedRecentFiles {}

pub(crate) struct RecentFiles {
    shell: Arc<dyn Shell>,
    pub(crate) visibility: Option<RecentFilesVisibility>,
    pub(super) files: Arc<[RecentFile]>,
    pub(crate) change_failed: bool,
    changing: bool,
    request: Option<Task<()>>,
}

impl RecentFiles {
    pub(crate) fn global(shell: Arc<dyn Shell>, cx: &mut App) -> Entity<Self> {
        if let Some(recent) = Self::existing(cx) {
            return recent;
        }
        let recent = cx.new(|_| Self {
            shell,
            visibility: None,
            files: Arc::default(),
            change_failed: false,
            changing: false,
            request: None,
        });
        cx.set_global(SharedRecentFiles(recent.clone()));
        recent
    }

    pub(crate) fn existing(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<SharedRecentFiles>()
            .map(|recent| recent.0.clone())
    }

    pub(crate) fn can_change(&self) -> bool {
        !self.changing
            && matches!(
                self.visibility,
                Some(RecentFilesVisibility::Shown | RecentFilesVisibility::Hidden)
            )
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.changing {
            self.load(None, cx);
        }
    }

    pub(crate) fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.can_change() {
            self.changing = true;
            self.change_failed = false;
            // A previous read can finish on its worker, but must not publish over the write.
            self.load(Some(visible), cx);
            cx.notify();
        }
    }

    fn load(&mut self, visibility_change: Option<bool>, cx: &mut Context<Self>) {
        let shell = Arc::clone(&self.shell);
        let (tx, rx) = flume::bounded(1);
        spawn_thread("home-recent", move || {
            let mut change_failed = false;
            if let Some(visible) = visibility_change
                && let Err(error) = shell.set_recent_files_visible(visible)
            {
                log::warn!("could not change File Explorer's recent files setting: {error}");
                change_failed = true;
            }
            let visibility = shell.recent_files_visibility();
            let mut files = if visibility == RecentFilesVisibility::Shown {
                shell.recent_files(RECENT_MAX)
            } else {
                Vec::new()
            };
            files.retain(|file| !super::recent_excluded(&file.path));
            files.truncate(RECENT_MAX);
            let _ = tx.send((visibility, files, change_failed));
        });
        self.request = Some(cx.spawn(async move |this, cx| {
            let loaded = rx.recv_async().await;
            let _ = this.update(cx, |this, cx| {
                this.request = None;
                this.changing = false;
                match loaded {
                    Ok((visibility, files, change_failed)) => {
                        this.visibility = Some(visibility);
                        this.files = files.into();
                        this.change_failed = change_failed;
                    }
                    Err(_) => this.change_failed = visibility_change.is_some(),
                }
                cx.notify();
            });
        }));
    }
}
