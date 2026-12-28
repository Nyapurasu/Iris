//! "Continue as administrator" (#586): an operation refused for lack of permission (in Program
//! Files, at the root of the system drive) runs again with the system's permission prompt, but
//! only once the user says so; nothing asks for permission by itself.
//!
//! - [`elevation_of`] picks out what can go through as administrator: items refused with "access
//!   denied", and nothing that was in use, missing or too long, which permission doesn't fix.
//! - A copy, move or delete asks on its own card: its progress toast and its row in the operation
//!   center turn into a request (`op_center::AdminAsk`, `view/toasts.rs`, `op_view.rs`) once its
//!   other items are done. A rename or a new item has no card, and asks in a dialog instead
//!   (`confirm.rs`). One Continue covers every item waiting; whatever is still refused as
//!   administrator is only reported, never asked about again.
//! - Run as administrator, the copy engine shows no window of its own, and would settle a name
//!   conflict by replacing what is there. A copy or move settles its names with the user first,
//!   in the same dialog as any other (`conflicts.rs`, `conflict_dialog.rs`), on the job's thread
//!   before anything runs; the platform layer stops the engine if a name is taken after that.
//! - The operation itself runs like any other job (`ops.rs`, `Explorer::run_elevated`), with
//!   nothing to undo. A "no" at the system's prompt changes nothing, and the card or the dialog
//!   asks again.

use std::path::{Path, PathBuf};

use gpui::Context;
use iris_core::failure::FailReason;
use iris_core::format::format_count;
use rust_i18n::t;

use super::Explorer;
use crate::op_center::{AdminAsk, AdminPhase, OpCenter};
use crate::shell::{FileOp, ShellError};

/// What can run again as administrator after `op` failed with `error`: the items refused with
/// "access denied" (a folder when something inside it was), or the whole operation when it was
/// refused before it started. `None` when nothing was refused for lack of permission: an item in
/// use, gone or with a path too long fails the same way as administrator. Whether the places are
/// ones elevation can help with is `Shell::can_elevate`'s to say.
pub(crate) fn elevation_of(op: &FileOp, error: &ShellError) -> Option<FileOp> {
    use iris_core::failure::{from_hresult, from_io};
    let denied: Vec<&Path> = match error {
        ShellError::Items { failed } => failed
            .iter()
            .filter(|f| f.reason == FailReason::AccessDenied)
            .map(|f| f.path.as_path())
            .collect(),
        ShellError::Os(e) | ShellError::Path { source: e, .. } => {
            return (from_hresult(e.code()) == FailReason::AccessDenied).then(|| op.clone());
        }
        ShellError::Io(e) => return (from_io(e) == FailReason::AccessDenied).then(|| op.clone()),
        _ => return None,
    };
    let again = roots_with(op, &denied)?;
    if matches!(again, FileOp::Copy { .. } | FileOp::Move { .. })
        && denied.iter().any(|path| !matches_denial(&again, path))
    {
        return None;
    }
    Some(again)
}

/// The part of `op` on the items `failed` names: each by itself, inside it, or (a copy or move)
/// where it was going; or by name alone, when the engine gave no path. `None` when none is.
fn roots_with(op: &FileOp, failed: &[&Path]) -> Option<FileOp> {
    if failed.is_empty() {
        return None;
    }
    let denied = failed;
    // A failure reported by name alone (the engine gave no path) still finds its item.
    let hit = |path: &Path| {
        denied.iter().any(|d| {
            iris_core::path::is_within(d, path)
                || (d.parent().is_none_or(|p| p.as_os_str().is_empty())
                    && path
                        .file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case(d.as_os_str())))
        })
    };
    let again = match op {
        FileOp::Copy { sources, dest } | FileOp::Move { sources, dest } => {
            // Reported by the item, or by where it was going.
            let sources: Vec<PathBuf> = sources
                .iter()
                .filter(|s| hit(s) || s.file_name().is_some_and(|n| hit(&dest.join(n))))
                .cloned()
                .collect();
            if sources.is_empty() {
                return None;
            }
            let dest = dest.clone();
            if matches!(op, FileOp::Copy { .. }) {
                FileOp::Copy { sources, dest }
            } else {
                FileOp::Move { sources, dest }
            }
        }
        FileOp::Delete { paths, recycle } => {
            let paths: Vec<PathBuf> = paths.iter().filter(|p| hit(p)).cloned().collect();
            if paths.is_empty() {
                return None;
            }
            FileOp::Delete {
                paths,
                recycle: *recycle,
            }
        }
        FileOp::RenameMany { items } => {
            let items: Vec<(PathBuf, String)> = items
                .iter()
                .filter(|(path, name)| hit(path) || hit(&path.with_file_name(name)))
                .cloned()
                .collect();
            if items.is_empty() {
                return None;
            }
            FileOp::RenameMany { items }
        }
        // One item: what failed is it.
        FileOp::Rename { .. } | FileOp::NewFolder { .. } | FileOp::NewFile { .. } => op.clone(),
    };
    Some(again)
}

/// A merge may have copied every sibling of an inaccessible child already.
/// Keep the refused path relative to the original root, even if Windows named
/// the destination instead. Never infer a path from a different source tree.
fn denied_part<'a>(path: &'a Path, root: &Path, target: &Path) -> Option<&'a Path> {
    if path.parent().is_none_or(|p| p.as_os_str().is_empty())
        && root
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(path.as_os_str()))
    {
        return Some(Path::new(""));
    }
    for prefix in [root, target] {
        if !iris_core::path::is_within(path, prefix) {
            continue;
        }
        let mut parts = path.components();
        for wanted in prefix.components() {
            let found = parts.next()?;
            if !iris_core::path::same(found.as_ref(), wanted.as_ref()) {
                return None;
            }
        }
        let rel = parts.as_path();
        return rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
            .then_some(rel);
    }
    None
}

fn matches_denial(op: &FileOp, path: &Path) -> bool {
    let (FileOp::Copy { sources, dest } | FileOp::Move { sources, dest }) = op else {
        return false;
    };
    let mut matches = sources.iter().filter(|root| {
        root.file_name()
            .is_some_and(|leaf| denied_part(path, root, &dest.join(leaf)).is_some())
    });
    matches.next().is_some() && matches.next().is_none()
}

pub(super) fn refused_parts(op: &FileOp, error: &ShellError) -> Vec<FileOp> {
    let (FileOp::Copy { sources, dest } | FileOp::Move { sources, dest }) = op else {
        return Vec::new();
    };
    let ShellError::Items { failed } = error else {
        return Vec::new();
    };
    let mut groups = std::collections::BTreeMap::<PathBuf, Vec<PathBuf>>::new();
    for root in sources {
        let Some(leaf) = root.file_name() else {
            continue;
        };
        let target = dest.join(leaf);
        let mut parts: Vec<_> = failed
            .iter()
            .filter(|f| f.reason == FailReason::AccessDenied)
            .filter_map(|f| denied_part(&f.path, root, &target))
            .collect();
        parts.sort_by_cached_key(|path| iris_core::path::key(path));
        let mut last: Option<&Path> = None;
        for rel in parts {
            if last.is_some_and(|p| p.as_os_str().is_empty() || iris_core::path::is_within(rel, p))
            {
                continue;
            }
            last = Some(rel);
            let (source, parent) = if rel.as_os_str().is_empty() {
                (root.clone(), dest.clone())
            } else {
                (
                    root.join(rel),
                    target.join(rel.parent().unwrap_or_else(|| Path::new(""))),
                )
            };
            groups.entry(parent).or_default().push(source);
        }
    }
    groups
        .into_iter()
        .map(|(dest, sources)| match op {
            FileOp::Copy { .. } => FileOp::Copy { sources, dest },
            _ => FileOp::Move { sources, dest },
        })
        .collect()
}

/// How many of `op`'s items failed (for any reason): all of them when the whole operation was
/// refused before it started.
pub(crate) fn failed_items(op: &FileOp, error: &ShellError) -> usize {
    match error {
        ShellError::Items { failed } | ShellError::Stopped { failed, .. } => {
            let paths: Vec<&Path> = failed.iter().map(|f| f.path.as_path()).collect();
            roots_with(op, &paths).map_or(0, |part| crate::op_center::item_count(&part))
        }
        _ => crate::op_center::item_count(op),
    }
}

/// The rest of a failure, apart from the items refused for lack of permission: what the error
/// toast still reports while the card or the dialog asks about those. `None` when permission is
/// all the operation lacked (every item that failed was refused, or the whole of it was).
pub(crate) fn other_failures(error: &ShellError) -> Option<ShellError> {
    let ShellError::Items { failed } = error else {
        return None;
    };
    let rest: Vec<_> = failed
        .iter()
        .filter(|f| f.reason != FailReason::AccessDenied)
        .cloned()
        .collect();
    (!rest.is_empty()).then_some(ShellError::Items { failed: rest })
}

/// Most characters of a name in the sentence that asks; a longer one keeps its start and its end
/// (the type) with "…" between, so the sentence stays short.
const SENTENCE_NAME: usize = 32;

/// `name`, cut in the middle to at most `max` characters.
pub(crate) fn shorten(name: &str, max: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= max || max < 3 {
        return name.to_owned();
    }
    let tail = (max - 1) / 3;
    let head = max - 1 - tail;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// The sentence that asks, naming what and where: "Copying to “Program Files” needs administrator
/// permission", "Deleting 3 items needs administrator permission".
pub(crate) fn sentence(op: &FileOp) -> String {
    let short = |path: &Path| shorten(&super::confirm::item_name(path), SENTENCE_NAME);
    let count = |n: usize| format_count(n);
    match op {
        FileOp::Copy { dest, .. } => t!("elevate.title_copy", place = short(dest)),
        FileOp::Move { dest, .. } => t!("elevate.title_move", place = short(dest)),
        FileOp::Delete { paths, .. } => match paths.as_slice() {
            [one] => t!("elevate.title_delete", name = short(one)),
            many => t!("elevate.title_delete_many", count = count(many.len())),
        },
        FileOp::Rename { path, .. } => t!("elevate.title_rename", name = short(path)),
        FileOp::RenameMany { items } => match items.as_slice() {
            [(one, _)] => t!("elevate.title_rename", name = short(one)),
            many => t!("elevate.title_rename_many", count = count(many.len())),
        },
        FileOp::NewFolder { parent, .. } => t!("elevate.title_new_folder", place = short(parent)),
        FileOp::NewFile { parent, .. } => t!("elevate.title_new_file", place = short(parent)),
    }
    .into_owned()
}

/// The first item waiting, by name: what a card about one item says under its sentence.
pub(crate) fn first_name(op: &FileOp) -> String {
    let path = match op {
        FileOp::Copy { sources: paths, .. }
        | FileOp::Move { sources: paths, .. }
        | FileOp::Delete { paths, .. } => paths.first().cloned(),
        FileOp::Rename { path, .. } => Some(path.clone()),
        FileOp::RenameMany { items } => items.first().map(|(path, _)| path.clone()),
        FileOp::NewFolder { parent, name } | FileOp::NewFile { parent, name } => {
            Some(parent.join(name))
        }
    };
    path.map_or_else(String::new, |p| super::confirm::item_name(&p))
}

/// The card's line under its sentence: how many items wait and how many are done (or the item's
/// name, for one), "Waiting for administrator approval…" while the system's prompt is up, and
/// "Not approved. Nothing was changed." after a no.
pub(crate) fn status(ask: &AdminAsk) -> String {
    match ask.phase {
        AdminPhase::Approving => t!("search.service_busy").into_owned(),
        AdminPhase::NotApproved => t!("elevate.not_approved").into_owned(),
        AdminPhase::Asking if ask.of > 1 && ask.done == 0 => {
            tn!("elevate.items_waiting", ask.waiting()).into_owned()
        }
        AdminPhase::Asking if ask.of > 1 => tn!(
            "elevate.waiting",
            ask.waiting(),
            done = format_count(ask.done)
        )
        .into_owned(),
        AdminPhase::Asking => first_name(&ask.op),
    }
}

impl Explorer {
    /// Continue, on a card (#586): the job runs again on the items waiting for permission, as
    /// administrator, after the system's prompt. A copy or move asks about the names taken in its
    /// destination first, on the job's thread, so nothing lands on a taken name without a
    /// decision; names the user settled before Continue, still as they were, aren't asked again.
    pub(crate) fn continue_admin(&mut self, job: u64, cx: &mut Context<Self>) {
        if let Some((op, progress, answers, parts)) = OpCenter::continue_admin(cx, job) {
            self.run_elevated(op, Some((job, progress)), answers, parts, cx);
        }
        cx.notify();
    }

    /// Runs `op` as administrator with no card or dialog asking first (tests of what running so
    /// does: settling names, the engine's run).
    #[cfg(test)]
    pub(crate) fn run_elevated_for_test(&mut self, op: FileOp, cx: &mut Context<Self>) {
        self.run_elevated(op, None, Vec::new(), Vec::new(), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::ItemFailure;

    fn failure(path: &str, reason: FailReason) -> ItemFailure {
        ItemFailure::new(PathBuf::from(path), reason, String::new())
    }

    fn copy(sources: &[&str], dest: &str) -> FileOp {
        FileOp::Copy {
            sources: sources.iter().map(PathBuf::from).collect(),
            dest: PathBuf::from(dest),
        }
    }

    /// Only items refused for lack of permission run again as administrator: a copy keeps the
    /// sources that were refused (by themselves, inside them, or where they were going), a delete
    /// the selected items holding a refused path. Items in use, gone or with a path too long
    /// aren't offered: permission doesn't fix them.
    #[cfg(windows)]
    #[test]
    fn retries_only_denied_components_in_any_case() {
        let op = copy(&[r"C:\Data\Work"], r"D:\Dest");
        let error = ShellError::Items {
            failed: vec![
                failure(r"C:\data\work\A.txt", FailReason::AccessDenied),
                failure(r"D:\DEST\work\b.txt", FailReason::AccessDenied),
            ],
        };
        let retry = super::elevation_of(&op, &error).unwrap();
        assert_eq!(
            super::refused_parts(&retry, &error),
            vec![copy(
                &[r"C:\Data\Work\A.txt", r"C:\Data\Work\b.txt"],
                r"D:\Dest\Work"
            )]
        );
    }

    #[test]
    fn only_access_denied_is_offered_to_run_as_administrator() {
        let op = copy(
            &[r"C:\s\a.txt", r"C:\s\b", r"C:\s\c.txt"],
            r"C:\Program Files\X",
        );
        let error = ShellError::Items {
            failed: vec![
                failure(r"C:\s\a.txt", FailReason::AccessDenied),
                failure(r"C:\Program Files\X\b\inner.dll", FailReason::AccessDenied),
                failure(r"C:\s\c.txt", FailReason::InUse),
            ],
        };
        assert_eq!(
            elevation_of(&op, &error),
            Some(copy(&[r"C:\s\a.txt", r"C:\s\b"], r"C:\Program Files\X"))
        );
        let parts = super::refused_parts(&op, &error);
        assert_eq!(
            parts,
            vec![
                copy(&[r"C:\s\a.txt"], r"C:\Program Files\X"),
                copy(&[r"C:\s\b\inner.dll"], r"C:\Program Files\X\b"),
            ]
        );
        let delete = FileOp::Delete {
            paths: vec![PathBuf::from(r"C:\.cache"), PathBuf::from(r"C:\other")],
            recycle: true,
        };
        let denied = ShellError::Items {
            failed: vec![failure(r"C:\.cache\x\y.bin", FailReason::AccessDenied)],
        };
        assert_eq!(
            elevation_of(&delete, &denied),
            Some(FileOp::Delete {
                paths: vec![PathBuf::from(r"C:\.cache")],
                recycle: true,
            })
        );
        for reason in [
            FailReason::InUse,
            FailReason::Gone,
            FailReason::PathTooLong,
            FailReason::ReadOnly,
            FailReason::BadName,
            FailReason::DiskFull,
            FailReason::Other,
        ] {
            let error = ShellError::Items {
                failed: vec![failure(r"C:\.cache", reason)],
            };
            assert_eq!(elevation_of(&delete, &error), None, "{reason:?}");
        }
        // Refused as a whole, before any item: the whole operation.
        let new_folder = FileOp::NewFolder {
            parent: PathBuf::from(r"C:\"),
            name: "New folder".into(),
        };
        let refused = ShellError::Io(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert_eq!(
            elevation_of(&new_folder, &refused),
            Some(new_folder.clone())
        );
        let missing = ShellError::Io(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert_eq!(elevation_of(&new_folder, &missing), None);
        assert_eq!(elevation_of(&new_folder, &ShellError::Unsupported), None);
        // Reported by name alone.
        let by_name = ShellError::Items {
            failed: vec![failure("C.TXT", FailReason::AccessDenied)],
        };
        assert_eq!(
            elevation_of(&op, &by_name),
            Some(copy(&[r"C:\s\c.txt"], r"C:\Program Files\X"))
        );
    }
}
