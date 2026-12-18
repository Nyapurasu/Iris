use super::{Row, Target};
use crate::settings::{LauncherExclusion, SettingsStore};
use gpui::App;
use iris_core::path::key as path_key;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

impl Row {
    pub(super) fn exclusion(&self) -> Option<LauncherExclusion> {
        Some(match &self.target {
            Target::App(id) => LauncherExclusion::App {
                id: id.clone(),
                label: self.label.clone(),
            },
            Target::System(id) => LauncherExclusion::System {
                id: (*id).to_string(),
                label: self.label.clone(),
            },
            Target::File(p) if self.is_folder() => LauncherExclusion::Folder(p.clone()),
            Target::File(p) => LauncherExclusion::File(p.clone()),
            Target::SearchSettings => return None,
        })
    }
}

pub(crate) fn exclude(rule: LauncherExclusion, cx: &mut App) {
    SettingsStore::global(cx).update(cx, |store, cx| {
        store.update(
            |s| {
                if !s.launcher_excluded.contains(&rule) {
                    s.launcher_excluded.push(rule);
                }
            },
            cx,
        );
    });
}
#[derive(Default)]
pub(super) struct Filters {
    paths: HashSet<String>,
    folders: HashSet<String>,
    apps: HashSet<String>,
    system: HashSet<String>,
    windows: Option<String>,
    hide_system: bool,
}
impl Filters {
    pub(super) fn new(rules: &[LauncherExclusion], hide_system: bool) -> Self {
        let mut f = Self {
            hide_system,
            windows: hide_system
                .then(|| std::env::var_os("SystemRoot").map(PathBuf::from))
                .flatten()
                .map(|p| path_key(&p)),
            ..Default::default()
        };
        for r in rules {
            match r {
                LauncherExclusion::File(p) => f.paths.insert(path_key(p)),
                LauncherExclusion::Folder(p) => f.folders.insert(path_key(p)),
                LauncherExclusion::App { id, .. } => f.apps.insert(id.to_lowercase()),
                LauncherExclusion::System { id, .. } => f.system.insert(id.clone()),
            };
        }
        f
    }
    pub(super) fn hides_command(&self, target: &Target) -> bool {
        match target {
            Target::App(id) => {
                self.apps.contains(&id.to_lowercase())
                    || (Path::new(id).is_absolute() && self.path_hidden(Path::new(id)))
            }
            Target::System(id) => self.system.contains(*id),
            _ => false,
        }
    }
    fn path_hidden(&self, p: &Path) -> bool {
        (!self.paths.is_empty() && self.paths.contains(&path_key(p)))
            || ((!self.folders.is_empty() || self.windows.is_some())
                && p.ancestors().any(|d| {
                    let k = path_key(d);
                    self.folders.contains(&k) || self.windows.as_ref() == Some(&k)
                }))
    }
    pub(super) fn hides_file(&self, p: &Path) -> bool {
        use std::os::windows::fs::MetadataExt as _;
        self.path_hidden(p)
            || (self.hide_system
                && std::fs::symlink_metadata(p).is_ok_and(|m| m.file_attributes() & 4 != 0))
    }
}
pub(crate) fn pick_paths(folder: bool, cx: &mut App) {
    let result = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: !folder,
        directories: folder,
        multiple: true,
        prompt: None,
    });
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = result.await {
            cx.update(|cx| {
                for path in paths {
                    exclude(
                        if folder {
                            LauncherExclusion::Folder(path)
                        } else {
                            LauncherExclusion::File(path)
                        },
                        cx,
                    );
                }
            });
        }
    })
    .detach();
}
