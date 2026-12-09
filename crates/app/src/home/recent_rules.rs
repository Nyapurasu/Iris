//! Path-specific exclusions from Iris's Recent list and Windows recent registrations.

use std::path::{Path, PathBuf};

use gpui::App;
use iris_core::path::{key, key_within, same};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

use super::RecentFiles;
use crate::settings::SettingsStore;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecentExclusion {
    pub path: PathBuf,
    pub folder: bool,
}

static EXCLUSIONS: RwLock<Vec<(String, bool)>> = RwLock::new(Vec::new());

pub(crate) fn apply_recent_exclusions(rules: &[RecentExclusion]) {
    *EXCLUSIONS.write() = rules
        .iter()
        .map(|rule| (key(&rule.path), rule.folder))
        .collect();
}

pub(crate) fn recent_excluded(path: &Path) -> bool {
    let rules = EXCLUSIONS.read();
    !rules.is_empty() && matches_path(&key(path), &rules)
}

fn matches_path(path: &str, rules: &[(String, bool)]) -> bool {
    rules.iter().any(|(rule_path, folder)| {
        if *folder {
            key_within(path, rule_path)
        } else {
            path == rule_path
        }
    })
}

pub(crate) fn is_recent_exclusion(path: &Path, folder: bool, cx: &mut App) -> bool {
    let store = SettingsStore::global(cx);
    store
        .read(cx)
        .settings
        .recent_exclusions
        .iter()
        .any(|rule| rule.folder == folder && same(&rule.path, path))
}

pub(crate) fn set_recent_exclusions(targets: Vec<(PathBuf, bool)>, excluded: bool, cx: &mut App) {
    SettingsStore::global(cx).update(cx, |store, cx| {
        store.update(
            |settings| {
                for (path, folder) in targets {
                    settings
                        .recent_exclusions
                        .retain(|rule| rule.folder != folder || !same(&rule.path, &path));
                    if excluded {
                        settings
                            .recent_exclusions
                            .push(RecentExclusion { path, folder });
                    }
                }
                apply_recent_exclusions(&settings.recent_exclusions);
            },
            cx,
        );
    });
    if let Some(recent) = RecentFiles::existing(cx) {
        recent.update(cx, RecentFiles::refresh);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusions_match_exact_files_and_folder_descendants() {
        let rules = [
            (key(Path::new(r"C:\a\secret")), true),
            (key(Path::new(r"C:\a\one.txt")), false),
        ];
        for path in [r"c:\A\Secret\sub\ab.txt", r"C:\a\ONE.txt"] {
            assert!(matches_path(&key(Path::new(path)), &rules));
        }
        for path in [
            r"C:\a\secret-backup\a.txt",
            r"C:\a\one.txt.bak",
            r"C:\a\sub\one.txt",
        ] {
            assert!(!matches_path(&key(Path::new(path)), &rules));
        }
    }
}
