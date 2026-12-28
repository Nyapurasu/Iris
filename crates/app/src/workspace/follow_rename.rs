//! A folder was renamed: tabs and panes showing it, or something under it, follow it to the new
//! path (#690), as File Explorer's do. Renamed in Iris, the favorites follow it too.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::{App, Context};

use super::Workspace;
use crate::settings::SettingsStore;

/// Items that were renamed together: the old path of each, by its key, and the new one.
pub(crate) struct Renames(HashMap<String, PathBuf>);

impl Renames {
    fn new<'a>(renamed: impl IntoIterator<Item = (&'a Path, &'a Path)>) -> Self {
        Self(
            renamed
                .into_iter()
                .map(|(from, to)| (iris_core::path::key(from), to.to_path_buf()))
                .collect(),
        )
    }

    /// Where `path` is now: `Some` when it, or a folder above it, was renamed.
    pub(crate) fn rebased(&self, path: &Path) -> Option<PathBuf> {
        let (ancestor, to) = path
            .ancestors()
            .find_map(|a| Some((a, self.0.get(&iris_core::path::key(a))?)))?;
        let rest: PathBuf = path
            .components()
            .skip(ancestor.components().count())
            .collect();
        Some(if rest.as_os_str().is_empty() {
            to.clone()
        } else {
            iris_core::remote::canonical(to.join(rest))
        })
    }

    /// Without the names that one item gave up and another took: which of the two a pane is on
    /// can't be told once the system's own notices, one for each rename, may have moved it.
    fn without_reused_names(mut self) -> Self {
        let new: HashMap<String, String> = self
            .0
            .iter()
            .map(|(from, to)| (iris_core::path::key(to), from.clone()))
            .collect();
        let reused = |name: &String| {
            self.0.contains_key(name) && new.get(name).is_some_and(|from| from != name)
        };
        let unclear: Vec<String> = self
            .0
            .iter()
            .filter(|(from, to)| reused(from) || reused(&iris_core::path::key(to)))
            .map(|(from, _)| from.clone())
            .collect();
        for from in unclear {
            self.0.remove(&from);
        }
        self
    }
}

impl Workspace {
    /// Every pane of this window follows the renames, the ones behind a page and in other tabs
    /// too, and so does the sidebar's tree, for each of the `pairs` (old path, new path) it lists.
    fn follow_renames(
        &mut self,
        renames: &Renames,
        pairs: &[(PathBuf, PathBuf)],
        cx: &mut Context<Self>,
    ) {
        for (from, to) in pairs {
            self.tree_folder_renamed(from, to, cx);
        }
        // Background workspace pages have no views to receive the live pane notification.
        // Only update this window's temporary locations, never the saved preset.
        for group in self.tabs.iter_mut().filter_map(|t| t.workspace.as_mut()) {
            let state = std::sync::Arc::make_mut(&mut group.state);
            for tab in &mut state.tabs {
                for path in tab.panes.iter_mut().chain(
                    tab.groups
                        .iter_mut()
                        .flat_map(|group| group.before.iter_mut().chain(&mut group.after)),
                ) {
                    if let Some(new) = renames.rebased(path) {
                        *path = new;
                    }
                }
            }
        }
        let views: Vec<_> = self
            .tabs
            .iter()
            .flat_map(|t| t.panes.iter().map(|p| p.view.clone()))
            .collect();
        for view in views {
            view.update(cx, |v, cx| v.follow_renames(renames, cx));
        }
    }
}

/// Every window's panes and tree follow the renames, given as `pairs` too.
fn windows_follow(renames: &Renames, pairs: &[(PathBuf, PathBuf)], cx: &mut App) {
    crate::tags::Tags::moved(pairs, cx);
    for window in cx.windows() {
        if let Some(workspace) = window.downcast::<Workspace>() {
            let _ = workspace.update(cx, |ws, _, cx| ws.follow_renames(renames, pairs, cx));
        }
    }
}

fn saved_paths(settings: &crate::settings::Settings) -> impl Iterator<Item = &PathBuf> {
    settings
        .favorites
        .iter()
        .flatten()
        .chain(&settings.pinned)
        .chain(&settings.home_pinned_files)
        .chain(&settings.recent)
        .chain(
            settings
                .favorite_groups
                .iter()
                .flat_map(|group| &group.folders),
        )
}

pub(crate) fn is_saved_folder(path: &Path, cx: &mut App) -> bool {
    let store = SettingsStore::global(cx);
    let key = iris_core::path::key(path);
    cx.try_global::<crate::tags::Tags>().is_some_and(|s| {
        s.items
            .iter()
            .any(|(k, _)| iris_core::path::key_within(k, &key))
    }) || saved_paths(&store.read(cx).settings)
        .any(|saved| iris_core::path::key_within(&iris_core::path::key(saved), &key))
}

#[derive(Clone)]
struct PendingPath {
    first_root: PathBuf,
    latest: PathBuf,
}

// One entry per affected bookmark, not per Shell notice. The settings keep
// the original name until the last destination has been checked off the UI.
#[derive(Default)]
struct PendingRenames {
    paths: HashMap<PathBuf, PendingPath>,
    check: Option<gpui::Task<()>>,
}
impl gpui::Global for PendingRenames {}

impl PendingRenames {
    fn follow<'a>(
        &mut self,
        saved: impl Iterator<Item = &'a PathBuf>,
        from: &Path,
        to: &Path,
    ) -> bool {
        let from_key = iris_core::path::key(from);
        let depth = from.components().count();
        let mut changed = false;
        for path in saved {
            let current = self.paths.get(path).map_or(path, |p| &p.latest);
            if iris_core::path::key_within(&iris_core::path::key(current), &from_key) {
                let rest: PathBuf = current.components().skip(depth).collect();
                let next = if rest.as_os_str().is_empty() {
                    to.to_owned()
                } else {
                    iris_core::remote::canonical(to.join(rest))
                };
                self.paths
                    .entry(path.clone())
                    .or_insert_with(|| PendingPath {
                        first_root: from.to_owned(),
                        latest: PathBuf::new(),
                    })
                    .latest = next;
                changed = true;
            }
        }
        changed
    }
}

fn verified_renames(paths: HashMap<PathBuf, PendingPath>) -> Renames {
    let mut checked = HashMap::new();
    for (saved, PendingPath { first_root, latest }) in paths {
        if saved == latest
            || iris_core::fs::is_network_path(&first_root)
            || iris_core::fs::is_network_path(&latest)
            || latest
                .iter()
                .any(|p| p.eq_ignore_ascii_case(std::ffi::OsStr::new("$Recycle.Bin")))
            || !matches!(latest.try_exists(), Ok(true))
        {
            continue;
        }
        if !iris_core::path::same(&saved, &latest)
            && (!matches!(first_root.try_exists(), Ok(false))
                || (first_root != saved && !matches!(saved.try_exists(), Ok(false))))
        {
            continue;
        }
        checked.insert(iris_core::path::key(&saved), latest);
    }
    Renames(checked)
}

pub(crate) fn follow_rename_everywhere(from: &Path, to: &Path, cx: &mut App) {
    let pair = [(from.to_path_buf(), to.to_path_buf())];
    windows_follow(&Renames::new([(from, to)]), &pair, cx);
    let store = SettingsStore::global(cx);
    let mut state = std::mem::take(cx.default_global::<PendingRenames>());
    if state.follow(saved_paths(&store.read(cx).settings), from, to) {
        // Replacing the task cancels its outstanding callback. Until the new
        // one completes, a second rename can still extend the first path.
        state.check = Some(cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(450))
                .await;
            let paths = cx.update(|cx| cx.default_global::<PendingRenames>().paths.clone());
            let renames = cx
                .background_executor()
                .spawn(async move { verified_renames(paths) })
                .await;
            cx.update(|cx| {
                cx.default_global::<PendingRenames>().paths.clear();
                if !renames.0.is_empty() {
                    store.update(cx, |store, cx| {
                        store.update(|s| s.follow_renames(&renames), cx);
                    });
                    super::reload_places_everywhere(cx);
                }
            });
        }));
    }
    *cx.default_global::<PendingRenames>() = state;
}

/// Iris renamed these items (old path, new path), in whichever way: every window follows, and so
/// do the favorites. The one place every rename ends in, its undo included.
pub(crate) fn follow_own_renames(pairs: &[(PathBuf, PathBuf)], cx: &mut App) {
    if pairs.is_empty() {
        return;
    }
    let renames = Renames::new(pairs.iter().map(|(from, to)| (&**from, &**to)));
    SettingsStore::global(cx).update(cx, |store, cx| {
        store.update(|settings| settings.follow_renames(&renames), cx);
    });
    windows_follow(&renames.without_reused_names(), pairs, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_external_renames_follow_the_latest_name_and_protect_reuse() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("old");
        let b = root.path().join("intermediate");
        let c = root.path().join("new");
        let saved = [a.clone(), a.join("sub")];
        let mut p = PendingRenames::default();
        assert!(p.follow(saved.iter(), &a, &b));
        assert!(p.follow(saved.iter(), &b, &c));
        assert_eq!(p.paths.len(), 2);
        std::fs::create_dir_all(c.join("sub")).unwrap();
        let verified = verified_renames(p.paths.clone());
        assert_eq!(verified.rebased(&a), Some(c.clone()));
        assert_eq!(verified.rebased(&a.join("sub")), Some(c.join("sub")));
        std::fs::create_dir(&a).unwrap();
        assert!(verified_renames(p.paths).0.is_empty());
    }

    /// An item, and what is inside it, moves to the new path; a name that only starts the same
    /// doesn't. In a batch where one item takes the name another gave up, each still goes to its
    /// own new name, and the panes are told of neither.
    #[test]
    fn renamed_paths_are_rebased_once() {
        let at = |name: &str| Path::new("top").join(name);
        let pairs = [("a", "b"), ("b", "c"), ("d", "e")].map(|(from, to)| (at(from), at(to)));
        let renames = Renames::new(pairs.iter().map(|(from, to)| (&**from, &**to)));
        assert_eq!(renames.rebased(&at("a")), Some(at("b")));
        assert_eq!(
            renames.rebased(&at("b").join("in").join("f.txt")),
            Some(at("c").join("in").join("f.txt"))
        );
        assert_eq!(renames.rebased(&at("ab")), None);
        assert_eq!(renames.rebased(Path::new("top")), None);
        let clear = renames.without_reused_names();
        assert_eq!(clear.rebased(&at("a")), None);
        assert_eq!(clear.rebased(&at("b")), None);
        assert_eq!(clear.rebased(&at("d")), Some(at("e")));
    }
}
