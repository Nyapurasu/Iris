//! File operations run for real in temp folders: copies, moves, renames, deletes, the Recycle
//! Bin, undo, settled conflicts, paths past `MAX_PATH`, and what the progress sink counts and
//! refuses.

use super::*;
use iris_core::failure::FailReason;
use std::fs;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use windows::Win32::UI::Shell::{FOF_ALLOWUNDO, FOF_NO_UI, IFileOperationProgressSink};

use super::recorder::Recorder;
use crate::types::{FileOp, Landing, OpOutcome, Placed, PutBack, Undo};
use crate::windows::purge;

/// Temp folder under %TEMP%, deleted afterwards. Real file operations in tests happen only
/// here, never on user files.
struct Sandbox(
    PathBuf,
    #[expect(dead_code, reason = "held for its Drop, which deletes the folder")] tempfile::TempDir,
);

impl Sandbox {
    fn new(tag: &str) -> Self {
        let guard = crate::windows::long_tempdir(&format!("arke-fileop-test-{tag}-"));
        Self(guard.path().to_path_buf(), guard)
    }

    fn file(&self, rel: &str, body: &str) -> PathBuf {
        let path = self.0.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, body).unwrap();
        path
    }

    fn names(&self, rel: &str) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.0.join(rel))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

impl Sandbox {
    /// Permanently deletes the Recycle Bin entries this sandbox put there, found by
    /// their original location (a path component named like the sandbox). Runs on drop,
    /// so it also covers a test that failed halfway. Other bin items are never touched.
    fn purge_own_recycled(&self) {
        let Some(own) = self
            .0
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
        else {
            return;
        };
        let Ok(items) = crate::windows::recycle::list() else {
            return;
        };
        let mine: Vec<crate::types::RecycledItem> = items
            .into_iter()
            .filter(|item| {
                item.from
                    .components()
                    .any(|c| c.as_os_str().to_string_lossy().to_lowercase() == own)
            })
            .collect();
        if !mine.is_empty() {
            let _ = purge_recycled(&mine, &crate::types::OpProgress::default());
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if self.0.starts_with(crate::windows::long_temp_dir()) {
            self.purge_own_recycled();
            // Verbatim: tests leave names and lengths only `\\?\` paths reach.
            let _ = fs::remove_dir_all(iris_core::path::verbatim(&self.0));
        }
    }
}

fn run(op: &FileOp) {
    assert_eq!(
        perform(op, None, true).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done),
        "{op:?}"
    );
}

#[test]
fn copy_move_rename_new_folder_delete_in_temp_dir() {
    let sb = Sandbox::new("ops");
    let a = sb.file(r"src\a.txt", "aaa");
    let b = sb.file(r"src\report.docx", "bbb");
    fs::create_dir_all(sb.0.join("dst")).unwrap();

    run(&FileOp::Copy {
        sources: vec![a.clone(), b.clone()],
        dest: sb.0.join("dst"),
    });
    assert_eq!(sb.names("dst"), ["a.txt", "report.docx"]);
    assert_eq!(sb.names("src"), ["a.txt", "report.docx"]);

    // Copying into the same folder auto-renames instead of overwriting.
    run(&FileOp::Copy {
        sources: vec![a.clone()],
        dest: sb.0.join("src"),
    });
    assert_eq!(sb.names("src").len(), 3);
    assert_eq!(fs::read_to_string(&a).unwrap(), "aaa");

    fs::create_dir_all(sb.0.join("moved")).unwrap();
    run(&FileOp::Move {
        sources: vec![b.clone()],
        dest: sb.0.join("moved"),
    });
    assert!(!b.exists());
    assert_eq!(sb.names("moved"), ["report.docx"]);

    run(&FileOp::Rename {
        path: sb.0.join(r"dst\a.txt"),
        new_name: "renamed.txt".into(),
    });
    assert!(sb.0.join(r"dst\renamed.txt").exists());

    run(&FileOp::NewFolder {
        parent: sb.0.join("dst"),
        name: "New folder".into(),
    });
    assert!(sb.0.join(r"dst\New folder").is_dir());

    // Permanent delete, so the test doesn't fill the real Recycle Bin.
    run(&FileOp::Delete {
        paths: vec![sb.0.join(r"dst\renamed.txt"), sb.0.join(r"dst\New folder")],
        recycle: false,
    });
    assert_eq!(sb.names("dst"), ["report.docx"]);
}

/// Creates a junction (no admin rights needed).
fn junction(link: &Path, target: &Path) {
    let ok = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "failed to create junction");
}

/// Copying and deleting a folder that holds a junction never follows it: the copy engine puts an
/// empty plain folder in its place (the target's files are neither copied nor touched), and
/// deleting removes the link only.
#[test]
fn copy_and_delete_leave_junction_targets_alone() {
    let sb = Sandbox::new("junction");
    let kept = sb.file(r"outside\keep.txt", "keep");
    let outside = kept.parent().unwrap().to_path_buf();
    sb.file(r"tree\a.txt", "a");
    junction(&sb.0.join(r"tree\linked"), &outside);
    fs::create_dir_all(sb.0.join("dst")).unwrap();

    run(&FileOp::Copy {
        sources: vec![sb.0.join("tree")],
        dest: sb.0.join("dst"),
    });
    assert_eq!(sb.names("dst/tree"), ["a.txt", "linked"]);
    assert_eq!(
        sb.names("outside"),
        ["keep.txt"],
        "copy wrote into the target"
    );
    let copied = fs::symlink_metadata(sb.0.join(r"dst\tree\linked")).unwrap();
    assert!(copied.is_dir() && !copied.file_type().is_symlink());
    assert!(
        sb.names(r"dst\tree\linked").is_empty(),
        "the copy must not pull in the target's files"
    );

    run(&FileOp::Delete {
        paths: vec![sb.0.join("tree"), sb.0.join("dst")],
        recycle: false,
    });
    assert!(!sb.0.join("tree").exists() && !sb.0.join("dst").exists());
    assert_eq!(
        fs::read_to_string(&kept).unwrap(),
        "keep",
        "delete followed the link"
    );
}

fn run_undoable(op: &FileOp) -> Undo {
    let (result, undo) = perform_undoable(op, None, true);
    assert_eq!(
        result.map_err(|e| e.to_string()),
        Ok(OpOutcome::Done),
        "{op:?}"
    );
    undo.unwrap_or_else(|| panic!("{op:?} has no undo step"))
}

#[test]
fn undo_puts_moved_renamed_and_recycled_items_back() {
    let sb = Sandbox::new("undo");
    let a = sb.file(r"src\a.txt", "aaa");
    let b = sb.file(r"src\report.docx", "bbb");
    fs::create_dir_all(sb.0.join("dst")).unwrap();

    // Move, then undo: back in place.
    let moved = run_undoable(&FileOp::Move {
        sources: vec![a.clone(), b.clone()],
        dest: sb.0.join("dst"),
    });
    assert_eq!(sb.names("src"), Vec::<String>::new());
    assert_eq!(
        undo(&moved, None, true).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert_eq!(sb.names("src"), ["a.txt", "report.docx"]);
    assert_eq!(sb.names("dst"), Vec::<String>::new());

    // Rename, then undo.
    let renamed = run_undoable(&FileOp::Rename {
        path: a.clone(),
        new_name: "renamed.txt".into(),
    });
    assert_eq!(
        undo(&renamed, None, true).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert_eq!(sb.names("src"), ["a.txt", "report.docx"]);

    // Copy and new item: undo removes what was created, by its actual (possibly
    // auto-renamed) name.
    let copied = run_undoable(&FileOp::Copy {
        sources: vec![a.clone()],
        dest: sb.0.join("src"),
    });
    let Undo::Remove(paths) = &copied else {
        panic!("{copied:?}");
    };
    assert_eq!(paths.len(), 1);
    assert!(paths[0].exists() && paths[0] != a, "{paths:?}");
    let created = run_undoable(&FileOp::NewFolder {
        parent: sb.0.join("dst"),
        name: "New folder".into(),
    });
    assert_eq!(created, Undo::Remove(vec![sb.0.join(r"dst\New folder")]));

    // Recycle, then undo: restored with no leftover bin entry. The temp test file sits in
    // the real Recycle Bin only briefly.
    let recycled = run_undoable(&FileOp::Delete {
        paths: vec![b.clone()],
        recycle: true,
    });
    assert!(!b.exists());
    let Undo::PutBack(items) = &recycled else {
        panic!("{recycled:?}");
    };
    let in_bin = PathBuf::from(&items[0].now);
    assert_eq!(
        undo(&recycled, None, true).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert_eq!(fs::read_to_string(&b).unwrap(), "bbb");
    if let Some(name) = in_bin.file_name().and_then(|n| n.to_str())
        && let Some(rest) = name.strip_prefix("$R")
    {
        {
            assert!(
                !in_bin.with_file_name(format!("$I{rest}")).exists(),
                "the $I record is left in the bin"
            );
        }
    }

    // Permanent delete has no undo.
    let (result, none) = perform_undoable(
        &FileOp::Delete {
            paths: vec![paths[0].clone()],
            recycle: false,
        },
        None,
        true,
    );
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    assert_eq!(none, None);
}

/// Recycle Bin: lists freshly recycled temp files with name, origin, size and deletion
/// time; purge removes only the given item; restore puts the other back. Only this test's
/// own temp files are touched; everything else in the bin is read only.
#[test]
fn recycle_bin_lists_purges_and_restores_temp_files() {
    // Clear leftovers from earlier failed runs (only this test's temp folders).
    let leftovers: Vec<crate::types::RecycledItem> = crate::windows::recycle::list()
        .unwrap()
        .into_iter()
        .filter(|item| {
            item.from.starts_with(crate::windows::long_temp_dir())
                && item.from.components().any(|c| {
                    c.as_os_str()
                        .to_string_lossy()
                        .starts_with("arke-fileop-test-bin-")
                })
        })
        .collect();
    let purge = |items: &[crate::types::RecycledItem]| {
        purge_recycled(items, &crate::types::OpProgress::default()).map_err(|e| e.to_string())
    };
    assert_eq!(purge(&leftovers), Ok(OpOutcome::Done));

    let sb = Sandbox::new("bin");
    let keep = sb.file(r"gone\keep.txt", "keep me");
    let drop = sb.file(r"gone\drop.txt", "drop");
    let dir = sb.0.join("gone").join("dir");
    sb.file(r"gone\dir\a.bin", "12345");
    run(&FileOp::Delete {
        paths: vec![keep.clone(), drop.clone(), dir.clone()],
        recycle: true,
    });
    assert!(!keep.exists() && !drop.exists() && !dir.exists());

    // The temp path may use 8.3 short names; compare canonical folders.
    let from = fs::canonicalize(sb.0.join("gone")).unwrap();
    let mine = || -> Vec<crate::types::RecycledItem> {
        let mut items: Vec<_> = crate::windows::recycle::list()
            .unwrap()
            .into_iter()
            .filter(|item| fs::canonicalize(&item.from).ok().as_ref() == Some(&from))
            .collect();
        items.sort_by(|a, b| a.name.cmp(&b.name));
        items
    };
    let listed = mine();
    let names: Vec<&str> = listed.iter().map(|item| item.name.as_str()).collect();
    assert_eq!(names, ["dir", "drop.txt", "keep.txt"]);
    let (dir_item, drop_item, keep_item) = (&listed[0], &listed[1], &listed[2]);
    assert!(dir_item.is_dir && !drop_item.is_dir && !keep_item.is_dir);
    assert_eq!(keep_item.size, 7);
    assert_eq!(
        dir_item.size, 5,
        "a folder's size is the sum of its contents"
    );
    let age = std::time::SystemTime::now()
        .duration_since(keep_item.deleted.expect("has a deletion time"))
        .expect("deletion time is not in the future");
    assert!(age < Duration::from_secs(600), "deleted just now: {age:?}");
    for item in &listed {
        assert!(in_recycle_bin(Path::new(&item.now)), "{}", item.now);
    }

    // A place outside the bin rejects the whole batch.
    let bystander = sb.file(r"gone\bystander.txt", "stay");
    let stray = crate::types::RecycledItem {
        now: bystander.to_str().unwrap().to_owned(),
        ..drop_item.clone()
    };
    assert!(purge(&[drop_item.clone(), stray]).is_err());
    assert!(bystander.exists());
    assert_eq!(mine().len(), 3);

    // Purge one file and one folder, `$R` data and `$I` record; the other item stays.
    let progress = crate::types::OpProgress::default();
    assert_eq!(
        purge_recycled(&[drop_item.clone(), dir_item.clone()], &progress)
            .map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    // The loose file, the folder and its child a.bin each advance progress.
    assert_eq!(progress.work_done.load(Ordering::Relaxed), 3);
    assert_eq!(progress.work_total.load(Ordering::Relaxed), 3);
    let left = mine();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].name, "keep.txt");
    for gone in [drop_item, dir_item] {
        let data = Path::new(&gone.now);
        let name = data.file_name().unwrap().to_str().unwrap();
        let info = data.with_file_name(format!("$I{}", &name[2..]));
        assert!(!data.exists() && !info.exists(), "{}", gone.now);
    }

    // Restore: back in the original folder, no leftover bin entry.
    let back = Undo::PutBack(vec![PutBack {
        now: keep_item.now.clone(),
        parent: keep_item.from.clone(),
        name: keep_item.name.clone(),
    }]);
    assert_eq!(
        undo(&back, None, true).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert_eq!(fs::read_to_string(&keep).unwrap(), "keep me");
    assert!(mine().is_empty());
    assert!(!drop.exists() && !dir.exists());
}

/// Windows must not ask again for permanent deletes. Runs non-silent like real use; if
/// Windows still shows a confirmation, the operation hangs and the test times out.
#[test]
fn permanent_delete_does_not_wait_for_a_windows_prompt() {
    let sb = Sandbox::new("noask");
    sb.file(r"gone\a.txt", "a");
    sb.file(r"gone\inner\b.txt", "b");
    let gone = sb.0.join("gone");
    let op = FileOp::Delete {
        paths: vec![gone.clone()],
        recycle: false,
    };
    let progress = std::sync::Arc::new(crate::types::OpProgress::default());
    let (tx, rx) = std::sync::mpsc::channel();
    let seen = Arc::clone(&progress);
    std::thread::spawn(move || {
        let _ = tx.send(perform_tracked(&op, None, &seen).0);
    });
    let result = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("permanent delete did not finish: Windows may be prompting");
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    assert!(!gone.exists());
    assert!(progress.done.load(std::sync::atomic::Ordering::Relaxed) >= 1);
}

/// Runs an operation the way the app does (Iris's progress, no Windows error UI), failing the
/// test instead of hanging if Windows shows a dialog.
fn tracked(op: FileOp) -> (Result<OpOutcome, PlatformError>, Option<Undo>) {
    tracked_with(op, &Arc::new(crate::types::OpProgress::default()))
}

fn tracked_with(
    op: FileOp,
    progress: &Arc<crate::types::OpProgress>,
) -> (Result<OpOutcome, PlatformError>, Option<Undo>) {
    let progress = Arc::clone(progress);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(perform_tracked(&op, None, &progress));
    });
    rx.recv_timeout(Duration::from_secs(30))
        .expect("the operation did not finish: Windows may be showing a dialog")
}

/// Runs a settled operation the way the app does, failing the test instead of hanging if
/// Windows shows a dialog.
fn settled(op: SettledOp) -> (Result<OpOutcome, PlatformError>, Option<Undo>) {
    let progress = Arc::new(crate::types::OpProgress::default());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(perform_settled(&op, None, &progress));
    });
    rx.recv_timeout(Duration::from_secs(30))
        .expect("the operation did not finish: Windows may be showing a dialog")
}

fn placed(source: &Path, folder: &Path, landing: Landing) -> Placed {
    Placed {
        source: source.to_path_buf(),
        folder: folder.to_path_buf(),
        landing,
    }
}

/// What the conflict dialog settles reaches the engine as it was decided, and Windows asks
/// nothing: a folder merges into the folder of its name, item by item; inside it, a file the
/// user chose to replace is replaced, one kept as both lands under its new name, and a
/// skipped one stays as it is. A name taken after Iris looked is refused, not written over.
/// A merging move removes the folder it emptied, and its undo brings it back.
#[test]
fn settled_operations_merge_replace_keep_both_and_refuse_late_names() {
    let sb = Sandbox::new("settled");
    let a = sb.file(r"src\Docs\a.txt", "new a");
    let b = sb.file(r"src\Docs\b.txt", "new b");
    sb.file(r"src\Docs\skip.txt", "new skip");
    sb.file(r"src\Docs\sub\c.txt", "new c");
    let old_a = sb.file(r"dest\Docs\a.txt", "old a");
    sb.file(r"dest\Docs\b.txt", "old b");
    let old_skip = sb.file(r"dest\Docs\skip.txt", "old skip");
    let (docs, into) = (sb.0.join(r"src\Docs"), sb.0.join(r"dest\Docs"));
    let meta = fs::metadata(&old_a).unwrap();
    let copy = FileOp::Copy {
        sources: vec![docs.clone()],
        dest: sb.0.join("dest"),
    };
    let op = SettledOp {
        items: vec![
            placed(&a, &into, Landing::Replaces),
            placed(&b, &into, Landing::Renamed("b (2).txt".into())),
            placed(&docs.join("sub"), &into, Landing::Free),
        ],
        replaced: vec![Seen {
            path: old_a.clone(),
            size: meta.len(),
            modified: meta.modified().ok(),
        }],
        ..SettledOp::plain(copy)
    };
    let (result, undo_step) = settled(op);
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    assert_eq!(
        sb.names(r"dest\Docs"),
        ["a.txt", "b (2).txt", "b.txt", "skip.txt", "sub"]
    );
    assert_eq!(fs::read_to_string(&old_a).unwrap(), "new a");
    assert_eq!(fs::read_to_string(into.join("b.txt")).unwrap(), "old b");
    assert_eq!(fs::read_to_string(into.join("b (2).txt")).unwrap(), "new b");
    assert_eq!(fs::read_to_string(&old_skip).unwrap(), "old skip");
    assert_eq!(
        fs::read_to_string(into.join(r"sub\c.txt")).unwrap(),
        "new c"
    );
    let Some(Undo::Remove(made)) = undo_step else {
        panic!("a copy's undo removes what it made");
    };
    assert!(
        !made
            .iter()
            .any(|p| iris_core::path::key(p) == iris_core::path::key(&into)),
        "the folder merged into is not the copy's to remove: {made:?}"
    );

    // Taken after Iris looked: refused and reported, and what is there stays.
    let late = sb.file(r"src\late.txt", "new late");
    let there = sb.file(r"dest\late.txt", "old late");
    let (result, _) = settled(SettledOp::unchecked(FileOp::Copy {
        sources: vec![late],
        dest: sb.0.join("dest"),
    }));
    let refused = failures_of(&result);
    assert!(
        !refused.is_empty()
            && refused
                .iter()
                .all(|(name, reason)| name == "late.txt" && *reason == FailReason::NameTaken),
        "{refused:?}"
    );
    assert_eq!(fs::read_to_string(&there).unwrap(), "old late");

    // A move that merges: the emptied folder goes, and undo brings it back with its item.
    let x = sb.file(r"moving\Docs\x.txt", "x");
    let moving = sb.0.join(r"moving\Docs");
    let (result, undo_step) = settled(SettledOp {
        items: vec![placed(&x, &into, Landing::Free)],
        emptied: vec![moving.clone()],
        ..SettledOp::plain(FileOp::Move {
            sources: vec![moving.clone()],
            dest: sb.0.join("dest"),
        })
    });
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    assert!(!moving.exists(), "the emptied folder is removed");
    assert!(into.join("x.txt").exists());
    let step = undo_step.expect("a move has an undo step");
    assert_eq!(
        undo_tracked(&step, None, &Arc::new(crate::types::OpProgress::default()))
            .map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert_eq!(fs::read_to_string(&x).unwrap(), "x");
    assert!(!into.join("x.txt").exists());
}

/// A paste of a folder onto a copy of itself with hundreds of names taken (#642), settled as
/// the dialog's "for all" buttons settle it, runs through the engine without a question and
/// within the test's time: every file the user chose to replace is replaced, every one kept
/// as both lands under its new name, every free one lands, and each counts as done.
#[test]
fn a_large_settled_paste_never_waits_on_a_question() {
    const FILES: usize = 400;
    const TAKEN: usize = 200;
    const KEPT: usize = 50;
    let sb = Sandbox::new("many-conflicts");
    let (pics, into) = (sb.0.join(r"src\Pics"), sb.0.join(r"dest\Pics"));
    let mut items = Vec::new();
    let mut replaced = Vec::new();
    for i in 0..FILES {
        let name = format!("pic{i:03}.txt");
        let source = sb.file(&format!(r"src\Pics\{name}"), "new");
        let landing = if i < TAKEN {
            let old = sb.file(&format!(r"dest\Pics\{name}"), "old");
            if i < TAKEN - KEPT {
                let meta = fs::metadata(&old).unwrap();
                replaced.push(Seen {
                    path: old,
                    size: meta.len(),
                    modified: meta.modified().ok(),
                });
                Landing::Replaces
            } else {
                Landing::Renamed(format!("pic{i:03} (2).txt"))
            }
        } else {
            Landing::Free
        };
        items.push(placed(&source, &into, landing));
    }
    let op = SettledOp {
        items,
        replaced,
        ..SettledOp::plain(FileOp::Copy {
            sources: vec![pics],
            dest: sb.0.join("dest"),
        })
    };
    let progress = Arc::new(crate::types::OpProgress::default());
    let (tx, rx) = std::sync::mpsc::channel();
    let running = Arc::clone(&progress);
    std::thread::spawn(move || {
        let _ = tx.send(perform_settled(&op, None, &running));
    });
    let (result, _) = rx
        .recv_timeout(Duration::from_secs(120))
        .expect("the paste did not finish: Windows may be waiting on a question");
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    assert_eq!(sb.names(r"dest\Pics").len(), FILES + KEPT);
    for i in 0..FILES {
        let at = into.join(format!("pic{i:03}.txt"));
        let expected = if (TAKEN - KEPT..TAKEN).contains(&i) {
            "old"
        } else {
            "new"
        };
        assert_eq!(fs::read_to_string(&at).unwrap(), expected, "{i}");
    }
    assert_eq!(
        fs::read_to_string(into.join("pic199 (2).txt")).unwrap(),
        "new"
    );
    assert_eq!(progress.done.load(Ordering::Relaxed), FILES as u64);
}

/// A folder whose path is past `MAX_PATH` (#645): `deep` under the sandbox, made by `\\?\`
/// path, with `abcdefg.zip` in it.
fn deep_folder(sb: &Sandbox) -> (PathBuf, PathBuf) {
    let deep =
        sb.0.join("a".repeat(iris_core::path::NAME_MAX))
            .join("b".repeat(100));
    fs::create_dir_all(iris_core::path::verbatim(&deep)).unwrap();
    let file = deep.join("abcdefg.zip");
    fs::write(iris_core::path::verbatim(&file), "zip").unwrap();
    assert!(iris_core::path::over_max_path(&file));
    (deep, file)
}

/// The names in `folder`, read by its `\\?\` path.
fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(iris_core::path::verbatim(folder))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn mixed_transfer_keeps_both_sources_and_their_undo_in_order() {
    let sb = Sandbox::new("sync-mixed");
    let local = sb.file(r"local\local.txt", "L");
    let synced = sb.file(r"synced\remote.txt", "S");
    let dest = sb.0.join("target");
    fs::create_dir(&dest).unwrap();
    let progress = || Arc::new(crate::types::OpProgress::default());
    crate::windows::cloud::with_test_root(&sb.0.join("synced"), || {
        let op = FileOp::Move {
            sources: vec![local.clone(), synced.clone()],
            dest: dest.clone(),
        };
        let (result, undo) = perform_tracked(&op, None, &progress());
        assert_eq!(result.unwrap(), OpOutcome::Done);
        assert_eq!(fs::read_to_string(dest.join("local.txt")).unwrap(), "L");
        assert_eq!(fs::read_to_string(dest.join("remote.txt")).unwrap(), "S");
        let back = undo.unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(
            undo_tracked(&back, None, &progress()).unwrap(),
            OpOutcome::Done
        );
        assert!(sb.names("target").is_empty());
        let op = FileOp::Copy {
            sources: vec![synced.clone(), local.clone()],
            dest: dest.clone(),
        };
        let (result, undo) = perform_tracked(&op, None, &progress());
        assert_eq!(result.unwrap(), OpOutcome::Done);
        assert_eq!(sb.names("target"), ["local.txt", "remote.txt"]);
        assert_eq!(undo.unwrap().len(), 2);
        let op = FileOp::RenameMany {
            items: vec![
                (local.clone(), "new-local.txt".into()),
                (synced.clone(), "new-sync.txt".into()),
            ],
        };
        let (result, undo) = perform_tracked(&op, None, &progress());
        assert_eq!(result.unwrap(), OpOutcome::Done);
        assert_eq!(sb.names("synced"), ["new-sync.txt"]);
        assert_eq!(
            undo_tracked(&undo.unwrap(), None, &progress()).unwrap(),
            OpOutcome::Done
        );
        assert_eq!(fs::read_to_string(&local).unwrap(), "L");
        assert_eq!(fs::read_to_string(&synced).unwrap(), "S");
    });
}

#[test]
fn synced_rename_and_undo_use_the_shell_even_for_long_names() {
    let sb = Sandbox::new("synced-rename");
    let (deep, file) = deep_folder(&sb);
    crate::windows::cloud::with_test_root(&sb.0, || {
        let op = FileOp::Rename {
            path: file.clone(),
            new_name: "renamed.zip".into(),
        };
        assert!(crate::windows::cloud::managed_item(&file));
        let progress = Arc::new(crate::types::OpProgress::default());
        let (result, back) = perform_tracked(&op, None, &progress);
        assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
        assert_eq!(names_in(&deep), ["renamed.zip"]);
        let progress = Arc::new(crate::types::OpProgress::default());
        assert_eq!(
            undo_tracked(&back.unwrap(), None, &progress).unwrap(),
            OpOutcome::Done
        );
        assert_eq!(names_in(&deep), ["abcdefg.zip"]);
    });
}

/// Past `MAX_PATH` (#645): a rename and its undo bring back the real name, not an 8.3 one; a
/// folder of the longest name a folder can hold is made, and one a unit longer is refused
/// with the reason and nothing made; a file is copied out and into such a folder.
#[test]
fn long_paths_rename_undo_create_and_copy() {
    let sb = Sandbox::new("long");
    let (deep, file) = deep_folder(&sb);
    let (result, undo_step) = tracked(FileOp::Rename {
        path: file.clone(),
        new_name: "a.zip".into(),
    });
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    assert_eq!(names_in(&deep), ["a.zip"]);
    let Some(Undo::PutBack(back)) = &undo_step else {
        panic!("a rename is put back: {undo_step:?}");
    };
    assert_eq!(back[0].name, "abcdefg.zip");
    let progress = Arc::new(crate::types::OpProgress::default());
    assert_eq!(
        undo_tracked(undo_step.as_ref().unwrap(), None, &progress).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert_eq!(
        names_in(&deep),
        ["abcdefg.zip"],
        "the real name, not an 8.3 one"
    );

    let longest = "c".repeat(iris_core::path::NAME_MAX);
    let (result, _) = tracked(FileOp::NewFolder {
        parent: deep.clone(),
        name: longest.clone(),
    });
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    assert!(names_in(&deep).contains(&longest));
    let (result, _) = tracked(FileOp::NewFolder {
        parent: deep.clone(),
        name: "d".repeat(iris_core::path::NAME_MAX + 1),
    });
    assert!(
        matches!(&result, Err(PlatformError::Items { failed }) if failed.len() == 1),
        "{result:?}"
    );
    assert_eq!(names_in(&deep).len(), 2, "nothing more was made");

    // The engine is handed the long folder by its 8.3 form, so only where the volume keeps
    // 8.3 names: copied out under its own name, and a file copied into the long folder.
    if long_path::short_form(&deep).is_none() {
        return;
    }
    fs::create_dir_all(sb.0.join("out")).unwrap();
    let (result, _) = settled(SettledOp::unchecked(FileOp::Copy {
        sources: vec![file],
        dest: sb.0.join("out"),
    }));
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    assert_eq!(sb.names("out"), ["abcdefg.zip"]);
    let short = sb.file(r"in\note.txt", "note");
    let (result, _) = settled(SettledOp::unchecked(FileOp::Copy {
        sources: vec![short],
        dest: deep.clone(),
    }));
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    assert!(names_in(&deep).contains(&"note.txt".to_owned()));
}

/// The same folder reached through a share (`\\localhost\C$`, #645), where the shell can't
/// parse a path past `MAX_PATH` at all: its items are still handed to the engine, and a
/// rename and its undo work. Skipped where the administrative share can't be reached or the
/// volume keeps no 8.3 names.
#[test]
fn long_paths_on_a_share_rename_and_reach_the_shell() {
    let sb = Sandbox::new("long-share");
    let (deep, file) = deep_folder(&sb);
    let local = sb.0.to_string_lossy().into_owned();
    let Some((drive, rest)) = local.split_once(":\\") else {
        return;
    };
    let share = |p: &Path| {
        let tail = p.strip_prefix(&sb.0).unwrap();
        PathBuf::from(format!(r"\\localhost\{drive}$\{rest}")).join(tail)
    };
    let (deep_unc, file_unc) = (share(&deep), share(&file));
    if fs::metadata(iris_core::path::verbatim(&file_unc)).is_err() {
        return;
    }
    let _com = Com::init().unwrap();
    if long_path::short_form(&deep_unc).is_some() {
        assert!(shell_item(&file_unc).is_ok(), "{}", file_unc.display());
    }
    let (result, undo_step) = tracked(FileOp::Rename {
        path: file_unc,
        new_name: "a.zip".into(),
    });
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    assert_eq!(names_in(&deep_unc), ["a.zip"]);
    assert_eq!(
        undo(&undo_step.unwrap(), None, true).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert_eq!(names_in(&deep), ["abcdefg.zip"]);
}

/// The sink finds a file the user chose to replace among thousands by its path, and the
/// engine's 8.3 form of its folder still finds it (#642, #645).
#[test]
fn the_guard_finds_files_to_replace_by_path() {
    let sb = Sandbox::new("guard-index");
    let seen = |path: PathBuf| Seen {
        path,
        size: 1,
        modified: None,
    };
    let guard = Guard::new(
        (0..5_000)
            .map(|i| seen(sb.0.join(format!("f{i}.txt"))))
            .collect(),
    );
    assert!(guard.replaced_at(&sb.0.join("F4999.TXT")).is_some());
    assert!(guard.replaced_at(&sb.0.join("other.txt")).is_none());
    let (deep, file) = deep_folder(&sb);
    let guard = Guard::new(vec![seen(file.clone())]);
    if let Some(short) = long_path::short_form(&deep) {
        assert_eq!(
            guard
                .replaced_at(&short.join("abcdefg.zip"))
                .map(|s| &s.path),
            Some(&file)
        );
    }
}

/// A same-volume move done by `perform_tracked` renames directly and records the same undo the
/// engine does: put back, in the order of the sources, and the undo restores everything.
#[test]
fn tracked_move_renames_and_undoes() {
    use std::sync::atomic::Ordering;
    let sb = Sandbox::new("fast-move");
    let a = sb.file(r"src\a.txt", "aaa");
    let b = sb.file(r"src\folder\b.txt", "bbb");
    fs::create_dir_all(sb.0.join("dst")).unwrap();
    let progress = Arc::new(crate::types::OpProgress::default());
    let (result, undo_step) = tracked_with(
        FileOp::Move {
            sources: vec![a, b.parent().unwrap().to_path_buf()],
            dest: sb.0.join("dst"),
        },
        &progress,
    );
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    assert_eq!(sb.names("src"), Vec::<String>::new());
    assert_eq!(sb.names("dst"), ["a.txt", "folder"]);
    assert_eq!(progress.done.load(Ordering::Relaxed), 2);
    assert_eq!(progress.bytes.load(Ordering::Relaxed), 0);
    let step = undo_step.expect("a move has an undo step");
    assert_eq!(step.len(), 2);
    assert_eq!(
        undo(&step, None, true).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert_eq!(sb.names("src"), ["a.txt", "folder"]);
    assert_eq!(sb.names("dst"), Vec::<String>::new());
}

/// #1131: a folder whose subfolder Iris watches (a tab still showing it) moves, renames and is
/// put back, though the watch's handle keeps Windows from moving it otherwise. A folder still
/// shown in its place is watched again once it is back.
#[test]
fn folders_iris_watches_inside_move_and_come_back() {
    use iris_core::fs::{ChangeEvent, Fs as _, RealFs};
    let sb = Sandbox::new("watched");
    sb.file(r"src\FolderA\dev\a.txt", "aaa");
    fs::create_dir_all(sb.0.join("Done")).unwrap();
    let rescans = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&rescans);
    let dev = sb.0.join(r"src\FolderA\dev");
    let watch = RealFs
        .watch_changes(
            &dev,
            Box::new(move |event: ChangeEvent| {
                if matches!(event, ChangeEvent::Rescan) {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
            }),
        )
        .unwrap();

    let (result, undo_step) = tracked(FileOp::Move {
        sources: vec![sb.0.join(r"src\FolderA")],
        dest: sb.0.join("Done"),
    });
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    assert_eq!(sb.names("Done"), ["FolderA"]);
    assert_eq!(rescans.load(Ordering::SeqCst), 0, "gone: not watched there");

    let step = undo_step.expect("a move has an undo step");
    assert_eq!(
        undo(&step, None, true).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert!(dev.join("a.txt").is_file());
    assert_eq!(rescans.load(Ordering::SeqCst), 1, "back: watched again");

    run(&FileOp::Rename {
        path: sb.0.join(r"src\FolderA"),
        new_name: "FolderB".into(),
    });
    assert_eq!(sb.names("src"), ["FolderB"]);
    drop(watch);
}

/// Items the fast path leaves alone (a junction) still go through the engine, and the undo of
/// both kinds is one list.
#[test]
fn tracked_move_sends_what_it_cannot_rename_to_the_engine() {
    let sb = Sandbox::new("fast-move-mixed");
    let a = sb.file(r"src\a.txt", "aaa");
    let target = sb.file(r"target\t.txt", "t");
    let link = sb.0.join(r"src\link");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(target.parent().unwrap())
        .output();
    if !made.is_ok_and(|o| o.status.success()) {
        return;
    }
    fs::create_dir_all(sb.0.join("dst")).unwrap();
    let (result, undo_step) = tracked(FileOp::Move {
        sources: vec![link.clone(), a],
        dest: sb.0.join("dst"),
    });
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    assert_eq!(sb.names("dst"), ["a.txt", "link"]);
    assert!(target.exists(), "the junction moved, not what it points to");
    let step = undo_step.expect("a move has an undo step");
    assert_eq!(step.len(), 2);
    assert_eq!(
        undo(&step, None, true).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert_eq!(sb.names("src"), ["a.txt", "link"]);
    let _ = fs::remove_dir(&link);
}

/// Recycling two folders where one holds a file in use: the engine reports both, the failed one
/// too, but only the folder that went to the bin counts as done.
#[test]
fn recycle_progress_counts_only_the_selected_items() {
    use std::sync::atomic::Ordering;
    let sb = Sandbox::new("recycle-count");
    sb.file(r"free\a.txt", "a");
    sb.file(r"free\deep\b.txt", "b");
    sb.file(r"busy\c.txt", "c");
    let locked = sb.file(r"busy\deep\locked.txt", "l");
    let (free, busy) = (sb.0.join("free"), sb.0.join("busy"));
    let holder = crate::windows::inuse::test_support::lock_in_other_process(&locked);
    let progress = Arc::new(crate::types::OpProgress::default());
    let (result, undo) = tracked_with(
        FileOp::Delete {
            paths: vec![free.clone(), busy.clone()],
            recycle: true,
        },
        &progress,
    );
    drop(holder);
    let error = result
        .as_ref()
        .map_or_else(ToString::to_string, |_| String::new());
    assert!(!free.exists(), "{error}");
    assert!(busy.exists(), "{error}");
    assert_eq!(progress.done.load(Ordering::Relaxed), 1, "{error}");
    if let Some(undo) = undo {
        let _ = super::undo(&undo, None, true);
    }
}

/// What the engine reports when a folder can't be recycled and goes for good after "Delete
/// permanently?": items inside it, a failure, the folder again. Each given item counts once.
#[test]
fn delete_progress_counts_each_given_item_once() {
    use windows::Win32::UI::Shell::{
        COPYENGINE_S_DONT_PROCESS_CHILDREN, COPYENGINE_S_USER_IGNORED,
    };
    let sb = Sandbox::new("top-items");
    let (a, b) = (sb.0.join("a"), sb.0.join("b"));
    let top = TopItems::new(&[a.clone(), b.clone()], &[]);
    assert!(!top.first_finish(&a.join("node_modules")));
    assert!(top.first_finish(&iris_core::path::verbatim(&a)));
    assert!(!top.first_finish(&a));
    assert!(top.first_finish(&PathBuf::from(b.to_string_lossy().to_uppercase())));
    assert!(!top.first_finish(&sb.0.join("c")));

    assert!(finished(windows::Win32::Foundation::S_OK));
    assert!(finished(COPYENGINE_S_DONT_PROCESS_CHILDREN));
    assert!(finished(
        windows::Win32::Foundation::ERROR_FILE_NOT_FOUND.to_hresult()
    ));
    assert!(!finished(COPYENGINE_S_USER_IGNORED));
    assert!(!finished(
        windows::Win32::Foundation::ERROR_ACCESS_DENIED.to_hresult()
    ));
}

/// While the engine's conflict dialog is open its items are pending, and a skipped one is
/// ignored: neither is "done" in the toast or the operation center.
#[test]
fn conflicting_items_count_only_once_settled() {
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, S_OK};
    use windows::Win32::UI::Shell::{COPYENGINE_S_PENDING, COPYENGINE_S_USER_IGNORED};
    let progress = Arc::new(crate::types::OpProgress::default());
    let recorder = Recorder {
        done: std::cell::RefCell::new(Vec::new()),
        progress: Some(Arc::clone(&progress)),
        failed: std::cell::RefCell::new(Vec::new()),
        top: None,
        guard: None,
    };
    let done = || progress.done.load(Ordering::Relaxed);
    // Three items wait for the user's choice: nothing is done yet.
    for _ in 0..3 {
        recorder.tick_for(COPYENGINE_S_PENDING);
    }
    assert_eq!(done(), 0);
    // Replace one, skip one, the last one is cancelled or fails.
    recorder.tick_for(S_OK);
    recorder.tick_for(COPYENGINE_S_USER_IGNORED);
    recorder.tick_for(ERROR_ACCESS_DENIED.to_hresult());
    assert_eq!(done(), 1);
    // "Replace all": the three settle as done.
    let all = Recorder {
        done: std::cell::RefCell::new(Vec::new()),
        progress: Some(Arc::clone(&progress)),
        failed: std::cell::RefCell::new(Vec::new()),
        top: None,
        guard: None,
    };
    for _ in 0..3 {
        all.tick_for(S_OK);
    }
    assert_eq!(done(), 4);
}

/// The engine asks nothing about a copy or move (nor run as administrator) and replaces
/// whatever has an item's name, so before each item the progress sink stops the operation when
/// the name was taken after Iris settled the conflicts, and lets through only free names, the
/// item itself and a file the user chose to replace while it is still the one they saw. A
/// cancel stops it before the next item the same way. The sink is called as the engine calls
/// it.
#[test]
fn the_sink_stops_before_overwriting_and_on_cancel() {
    let _com = Com::init().unwrap();
    let sb = Sandbox::new("guard");
    let a = sb.file(r"src\a.txt", "new");
    let b = sb.file(r"src\b.txt", "new");
    sb.file(r"dest\a.txt", "old");
    let dest = sb.0.join("dest");
    let progress = Arc::new(crate::types::OpProgress::default());
    let sink = |replaced: Vec<Seen>| -> IFileOperationProgressSink {
        Recorder {
            done: std::cell::RefCell::new(Vec::new()),
            progress: Some(Arc::clone(&progress)),
            failed: std::cell::RefCell::new(Vec::new()),
            top: None,
            guard: Some(Guard::new(replaced)),
        }
        .into()
    };
    let (a_item, b_item) = (shell_item(&a).unwrap(), shell_item(&b).unwrap());
    let dest_item = shell_item(&dest).unwrap();
    let code = |result: windows::core::Result<()>| result.map_err(|e| e.code());

    let nobody = sink(Vec::new());
    // SAFETY: valid interfaces; no new name.
    let taken = unsafe { nobody.PreCopyItem(0, &a_item, &dest_item, PCWSTR::null()) };
    assert_eq!(code(taken), Err(NAME_TAKEN), "a.txt is in dest already");
    // SAFETY: valid interfaces; no new name.
    let free = unsafe { nobody.PreCopyItem(0, &b_item, &dest_item, PCWSTR::null()) };
    assert_eq!(code(free), Ok(()), "b.txt is free there");
    let both = wide("a (2).txt");
    // SAFETY: valid interfaces and a live wide string.
    let kept = unsafe { nobody.PreMoveItem(0, &a_item, &dest_item, PCWSTR(both.as_ptr())) };
    assert_eq!(code(kept), Ok(()), "kept both, under a free name");
    let onto_a = wide("a.txt");
    // SAFETY: a valid interface and a live wide string.
    let renamed = unsafe { nobody.PreRenameItem(0, &b_item, PCWSTR(onto_a.as_ptr())) };
    assert_eq!(code(renamed), Err(NAME_TAKEN), "a rename onto src\\a.txt");
    let case = wide("B.txt");
    // SAFETY: a valid interface and a live wide string.
    let recased = unsafe { nobody.PreRenameItem(0, &b_item, PCWSTR(case.as_ptr())) };
    assert_eq!(code(recased), Ok(()), "only the case changes");
    // SAFETY: nobody wraps the Recorder made above on this thread; as_impl returns it.
    let recorded = unsafe { windows::core::AsImpl::<Recorder>::as_impl(&nobody) };
    let key = |p: &Path| iris_core::path::key(p);
    let refused: Vec<String> = failures(recorded.failed.take())
        .iter()
        .map(|f| key(&f.path))
        .collect();
    assert_eq!(refused, [key(&dest.join("a.txt")), key(&a)]);

    let old = fs::metadata(dest.join("a.txt")).unwrap();
    let seen = |size: u64| Seen {
        path: dest.join("a.txt"),
        size,
        modified: old.modified().ok(),
    };
    let changed = sink(vec![seen(old.len() + 1)]);
    // SAFETY: valid interfaces; no new name.
    let other = unsafe { changed.PreCopyItem(0, &a_item, &dest_item, PCWSTR::null()) };
    assert_eq!(
        code(other),
        Err(NAME_TAKEN),
        "not the file the user chose to replace"
    );
    let replacing = sink(vec![seen(old.len())]);
    // SAFETY: valid interfaces; no new name.
    let chosen = unsafe { replacing.PreCopyItem(0, &a_item, &dest_item, PCWSTR::null()) };
    assert_eq!(code(chosen), Ok(()), "the user chose to replace it");
    progress.cancel.store(true, Ordering::Relaxed);
    // SAFETY: valid interfaces; no new name.
    let stopped = unsafe { replacing.PreCopyItem(0, &b_item, &dest_item, PCWSTR::null()) };
    assert_eq!(
        code(stopped),
        Err(ERROR_CANCELLED.to_hresult()),
        "cancelled"
    );
}

fn failures_of(result: &Result<OpOutcome, PlatformError>) -> Vec<(String, FailReason)> {
    match result {
        Err(PlatformError::Items { failed }) => {
            failed.iter().map(|f| (f.name(), f.reason)).collect()
        }
        other => panic!("expected item failures, got {other:?}"),
    }
}

/// Recycling a batch where one item is held open by another program, one has a name the
/// shell can't parse and one is already gone: the rest are recycled, the failures are named
/// with their reasons (and the program), and only what was recycled can be undone.
#[test]
fn recycle_keeps_going_and_names_what_failed() {
    let sb = Sandbox::new("recycle-mixed");
    let a = sb.file(r"m\a.txt", "a");
    let locked = sb.file(r"m\locked.txt", "l");
    let c = sb.file(r"m\c.txt", "c");
    let dotted = sb.0.join(r"m\dotted.");
    fs::write(iris_core::path::verbatim(&dotted), "d").unwrap();
    let gone = sb.0.join(r"m\gone.txt");
    let holder = crate::windows::inuse::test_support::lock_in_other_process(&locked);
    let pid = holder.0.id();

    let (result, undo) = tracked(FileOp::Delete {
        paths: vec![a.clone(), locked.clone(), dotted, gone, c.clone()],
        recycle: true,
    });
    let error = result
        .as_ref()
        .map_or_else(ToString::to_string, |_| String::new());
    let failures = failures_of(&result);
    drop(holder);
    assert_eq!(
        failures,
        [
            ("dotted.".to_owned(), FailReason::BadName),
            ("locked.txt".to_owned(), FailReason::InUse),
        ],
        "{error}"
    );
    if let Err(PlatformError::Items { failed }) = &result {
        let held = &failed[1].holders;
        assert!(held.iter().any(|h| h.pid == pid), "{held:?}");
    }
    assert!(error.contains(&format!("PID {pid}")), "{error}");
    assert!(!a.exists() && !c.exists());
    assert!(locked.exists());

    // Undo puts back exactly the two recycled files (and nothing stays in the bin).
    let undo = undo.expect("the recycled files can be undone");
    let Undo::PutBack(items) = &undo else {
        panic!("{undo:?}");
    };
    let mut names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["a.txt", "c.txt"]);
    assert_eq!(
        super::undo(&undo, None, true).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert!(a.exists() && c.exists());
}

/// The copy engine gives up silently on a folder holding names like `x.` or `con`. That is
/// reported as a failure saying why, not as "cancelled".
#[test]
fn recycling_a_folder_with_unrecyclable_names_says_why() {
    let sb = Sandbox::new("recycle-names");
    let top = sb.0.join("weird");
    fs::create_dir_all(&top).unwrap();
    for name in ["con", "x."] {
        fs::write(iris_core::path::verbatim(&top.join(name)), "x").unwrap();
    }
    let (result, undo) = tracked(FileOp::Delete {
        paths: vec![top.clone()],
        recycle: true,
    });
    assert_eq!(
        failures_of(&result),
        [("weird".to_owned(), FailReason::BadNameInside)]
    );
    assert!(undo.is_none());
    assert!(top.exists());
    // Permanently deleting it works.
    assert_eq!(
        tracked(FileOp::Delete {
            paths: vec![top.clone()],
            recycle: false,
        })
        .0
        .map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert!(!top.exists());
}

/// A file deep enough that its path is over 260 characters is recycled and put back under its
/// real name, not its 8.3 short name.
#[test]
fn long_paths_recycle_and_undo_by_their_real_names() {
    let sb = Sandbox::new("recycle-long");
    let mut deep = sb.0.join("long");
    while deep.as_os_str().len() < 280 {
        deep = deep.join("a_fairly_long_folder_name_0123456789");
    }
    fs::create_dir_all(iris_core::path::verbatim(&deep)).unwrap();
    let file = deep.join("deep_file_with_a_long_name.txt");
    fs::write(iris_core::path::verbatim(&file), "x").unwrap();
    let (result, undo) = tracked(FileOp::Delete {
        paths: vec![file.clone()],
        recycle: true,
    });
    assert_eq!(result.map_err(|e| e.to_string()), Ok(OpOutcome::Done));
    let undo = undo.expect("recycled");
    let Undo::PutBack(items) = &undo else {
        panic!("{undo:?}");
    };
    assert_eq!(items[0].name, "deep_file_with_a_long_name.txt");
    assert_eq!(
        super::undo(&undo, None, true).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert!(fs::metadata(iris_core::path::verbatim(&file)).is_ok());
}

#[test]
fn missing_source_is_an_error_not_a_panic() {
    let sb = Sandbox::new("missing");
    let result = perform(
        &FileOp::Copy {
            sources: vec![sb.0.join("nope.txt")],
            dest: sb.0.clone(),
        },
        None,
        true,
    );
    assert!(result.is_err(), "{result:?}");
}

/// Timing for #9, not a check. Run with
/// `cargo nextest run -p iris-app --run-ignored only bulk_delete_timing --no-capture`.
/// Uses this test's own temp folders; what it puts in the Recycle Bin is purged at the end.
#[test]
#[ignore = "benchmark: writes 3 x 20,000 files to %TEMP% and uses the Recycle Bin"]
#[expect(
    clippy::print_stderr,
    reason = "a benchmark run by hand prints its timings"
)]
fn bulk_delete_timing() {
    use std::time::Instant;
    const N: usize = 20_000;
    let make = |sb: &Sandbox, name: &str| -> PathBuf {
        let dir = sb.0.join(name);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..N {
            fs::write(dir.join(format!("f{i:05}.txt")), b"x").unwrap();
        }
        dir
    };
    let sb = Sandbox::new("bench");

    let dir = make(&sb, "engine");
    let progress = std::sync::Arc::new(crate::types::OpProgress::default());
    let started = Instant::now();
    let (result, _) = perform_tracked(
        &FileOp::Delete {
            paths: vec![dir],
            recycle: true,
        },
        None,
        &progress,
    );
    eprintln!(
        "recycle, IFileOperation as Iris runs it: {:?} ({:?})",
        started.elapsed(),
        result.map_err(|e| e.to_string())
    );

    let dir = make(&sb, "legacy");
    // A list of one path: the list ends with a second NUL.
    let mut from = wide(&dir);
    from.push(0);
    let mut op = windows::Win32::UI::Shell::SHFILEOPSTRUCTW {
        wFunc: windows::Win32::UI::Shell::FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NO_UI.0) as u16,
        ..Default::default()
    };
    let started = Instant::now();
    // SAFETY: `from` is double-NUL terminated and outlives the call.
    let code = unsafe { windows::Win32::UI::Shell::SHFileOperationW(&raw mut op) };
    eprintln!(
        "recycle, SHFileOperation: {:?} (code {code})",
        started.elapsed()
    );

    let dir = make(&sb, "purge");
    let started = Instant::now();
    let result = purge::purge(&[dir], &crate::types::OpProgress::default());
    eprintln!(
        "permanent delete, win_purge: {:?} ({:?})",
        started.elapsed(),
        result.map_err(|e| e.to_string())
    );

    // Only what this benchmark recycled, now or in an earlier interrupted run: items whose
    // origin is one of its sandboxes.
    let mine: Vec<crate::types::RecycledItem> = crate::windows::recycle::list()
        .unwrap()
        .into_iter()
        .filter(|item| {
            item.from.starts_with(crate::windows::long_temp_dir())
                && item.from.components().any(|c| {
                    c.as_os_str()
                        .to_string_lossy()
                        .starts_with("arke-fileop-test-bench-")
                })
        })
        .collect();
    eprintln!("purging {} recycled benchmark folders", mine.len());
    assert_eq!(
        purge_recycled(&mine, &crate::types::OpProgress::default()).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    // Sandboxes of earlier interrupted runs.
    for leftover in fs::read_dir(crate::windows::long_temp_dir())
        .unwrap()
        .flatten()
    {
        if leftover
            .file_name()
            .to_string_lossy()
            .starts_with("arke-fileop-test-bench-")
        {
            let _ = fs::remove_dir_all(leftover.path());
        }
    }
}

#[test]
fn windows_create_keeps_both_and_records_the_actual_new_item() {
    let sb = Sandbox::new("windows-create");
    for folder in [false, true] {
        let name = if folder { "folder" } else { "sample.txt" };
        let original = sb.0.join(name);
        for collision in [false, true] {
            let p = Arc::new(crate::types::OpProgress::default());
            p.windows_create.set(()).unwrap();
            let parent = sb.0.clone();
            let name = name.to_owned();
            let op = if folder {
                FileOp::NewFolder { parent, name }
            } else {
                FileOp::NewFile { parent, name }
            };
            let (result, undo) = tracked_with(op, &p);
            assert!(matches!(result, Ok(OpOutcome::Done)), "{result:?}");
            let Some(Undo::Remove(paths)) = undo else {
                panic!("missing undo")
            };
            let [made] = paths.as_slice() else {
                panic!("one item expected")
            };
            assert_eq!(made != &original, collision);
            assert_eq!(made.is_dir(), folder);
            let proof = crate::windows::creation::single(made, *p.created.get().unwrap());
            assert!(crate::windows::creation::unchanged(made, &proof));
            let marker = if folder {
                original.join("keep")
            } else {
                original.clone()
            };
            if collision {
                assert_eq!(fs::read(marker).unwrap(), b"original");
            } else {
                fs::write(marker, b"original").unwrap();
            }
        }
    }
}

#[test]
fn tracked_local_creates_record_undo_and_never_replace_an_existing_file() {
    let sb = Sandbox::new("create-tracked");
    let folder = sb.0.join("folder");
    let (result, undo) = tracked(FileOp::NewFolder {
        parent: sb.0.clone(),
        name: "folder".into(),
    });
    assert!(matches!(result, Ok(OpOutcome::Done)), "{result:?}");
    assert!(folder.is_dir());
    assert!(matches!(undo, Some(Undo::Remove(paths)) if paths == [folder.clone()]));
    let op = FileOp::NewFile {
        parent: folder.clone(),
        name: "draft.txt".into(),
    };
    let file = folder.join("draft.txt");
    let (result, undo) = tracked(op.clone());
    assert!(matches!(result, Ok(OpOutcome::Done)), "{result:?}");
    assert_eq!(fs::metadata(&file).unwrap().len(), 0);
    assert!(matches!(undo, Some(Undo::Remove(paths)) if paths == [file.clone()]));
    fs::write(&file, "keep").unwrap();
    let (result, undo) = tracked(op);
    assert_eq!(fs::read_to_string(&file).unwrap(), "keep");
    assert!(undo.is_none());
    assert!(matches!(result, Err(PlatformError::Items { failed })
        if matches!(failed.as_slice(), [one] if one.reason == FailReason::NameTaken)));
    let (result, undo) = tracked(FileOp::NewFolder {
        parent: sb.0.clone(),
        name: "folder".into(),
    });
    assert!(undo.is_none());
    assert!(matches!(result, Err(PlatformError::Items { failed })
        if matches!(failed.as_slice(), [one] if one.reason == FailReason::NameTaken)));
    assert_eq!(fs::read_to_string(&file).unwrap(), "keep");
    assert_eq!(sb.names("folder"), ["draft.txt"]);
}

#[test]
fn copying_a_folder_beside_itself_records_the_actual_duplicate() {
    use crate::types::FileItemOutcome;
    let sb = Sandbox::new("folder-duplicate");
    let original = sb.file(r"src\folder\a.txt", "sample");
    let source = sb.0.join(r"src\folder");
    let dest = sb.0.join("src");
    let held = fs::read_dir(&source).unwrap();
    let progress = Arc::new(crate::types::OpProgress::default());
    let records = progress.duplicate_results.get_or_init(Default::default);
    let (result, undo) = tracked_with(
        FileOp::Copy {
            sources: vec![source.clone()],
            dest: dest.clone(),
        },
        &progress,
    );
    drop(held);
    assert!(matches!(result, Ok(OpOutcome::Done)), "{result:?}");
    let records = records.lock();
    let item = records
        .iter()
        .find(|entry| iris_core::path::same(&entry.source, &source))
        .unwrap_or_else(|| panic!("{records:?} {undo:?} {:?}", sb.names("src")));
    let FileItemOutcome::Done(Some(copy)) = &item.outcome else {
        panic!("missing duplicate")
    };
    assert!(iris_core::path::same(copy.parent().unwrap(), &dest));
    assert!(!iris_core::path::same(copy, &source));
    assert_eq!(records.len(), 1);
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "sample");
    assert_eq!(fs::read_to_string(original).unwrap(), "sample");
    assert!(undo.is_some());
}

#[test]
fn batch_reports_actual_copy_targets_and_preflight_failures() {
    use crate::types::{FileItemOutcome, FileItemResult};
    let sb = Sandbox::new("file-batch");
    let first = sb.file(r"src\a.txt", "a");
    let gone = sb.0.join(r"src\missing.txt");
    let second = sb.file(r"src\b.txt", "b");
    let progress = Arc::new(crate::types::OpProgress::default());
    let records = progress.item_results.get_or_init(Default::default);
    let (result, undo) = tracked_with(
        FileOp::Copy {
            sources: vec![first.clone(), gone.clone(), second.clone()],
            dest: first.parent().unwrap().to_path_buf(),
        },
        &progress,
    );
    assert!(matches!(result, Err(PlatformError::Items { .. })));
    let results = std::mem::take(&mut *records.lock());
    assert_eq!(results.len(), 3);
    assert!(results.contains(&FileItemResult {
        source: gone,
        outcome: FileItemOutcome::Failed
    }));
    for (source, contents) in [(first, "a"), (second, "b")] {
        let item = results
            .iter()
            .find(|item| iris_core::path::same(&item.source, &source))
            .unwrap_or_else(|| panic!("no result for {source:?}: {results:?}"));
        let FileItemOutcome::Done(Some(target)) = &item.outcome else {
            panic!("the engine did not provide a destination");
        };
        assert!(!iris_core::path::same(&source, target));
        assert_eq!(fs::read_to_string(target).unwrap(), contents);
    }
    assert_eq!(undo.unwrap().len(), 2);
}

#[test]
fn a_settled_batch_never_takes_a_child_of_a_replaced_source() {
    let sb = Sandbox::new("file-batch-replaced-source");
    let child = sb.file(r"src\picked.txt\child.txt", "outside the selection");
    let source = child.parent().unwrap().to_path_buf();
    let dest = sb.0.join("dst");
    fs::create_dir(&dest).unwrap();
    let op = SettledOp {
        items: vec![Placed {
            source: child,
            folder: dest.clone(),
            landing: Landing::Free,
        }],
        ..SettledOp::plain(FileOp::Copy {
            sources: vec![source],
            dest: dest.clone(),
        })
    };
    let progress = Arc::new(crate::types::OpProgress::default());
    progress.item_results.get_or_init(Default::default);
    let (result, undo) = perform_settled(&op, None, &progress);
    assert!(matches!(result, Err(PlatformError::Items { .. })));
    assert!(undo.is_none());
    assert_eq!(fs::read_dir(dest).unwrap().count(), 0);
}

#[test]
fn batch_move_and_rename_report_original_paths_and_keep_undo() {
    use crate::types::FileItemOutcome;
    let sb = Sandbox::new("file-batch-move-rename");
    let first = sb.file(r"src\a.txt", "a");
    let second = sb.file(r"src\b.txt", "b");
    let dest = sb.0.join("dst");
    fs::create_dir(&dest).unwrap();
    let moved = [dest.join("a.txt"), dest.join("b.txt")];
    let renamed = [dest.join("c.txt"), dest.join("d.txt")];
    let assert_records = |op, from: &[PathBuf], to: &[PathBuf]| {
        let progress = Arc::new(crate::types::OpProgress::default());
        let records = progress.item_results.get_or_init(Default::default);
        let (result, undo) = tracked_with(op, &progress);
        assert!(matches!(result, Ok(OpOutcome::Done)), "{result:?}");
        assert_eq!(undo.unwrap().len(), 2);
        for (source, destination) in from.iter().zip(to) {
            let records = records.lock();
            assert!(
                records.iter().any(|item| {
                    iris_core::path::same(&item.source, source)
                        && matches!(&item.outcome, FileItemOutcome::Done(Some(path))
                            if iris_core::path::same(path, destination))
                }),
                "{source:?} -> {destination:?}, recorded {records:?}"
            );
            drop(records);
            assert!(!source.exists() && destination.exists());
        }
    };
    let sources = vec![first, second];
    assert_records(
        FileOp::Move {
            sources: sources.clone(),
            dest,
        },
        &sources,
        &moved,
    );
    assert_records(
        FileOp::RenameMany {
            items: vec![
                (moved[0].clone(), "c.txt".into()),
                (moved[1].clone(), "d.txt".into()),
            ],
        },
        &moved,
        &renamed,
    );
}

/// Exercise the Windows drag source and an alternate destination using only our own files.
#[test]
fn recycle_bin_drag_ids_and_restore_elsewhere() {
    let sb = Sandbox::new("bin-drag");
    let file = sb.file(r"origin\example.txt", "example");
    let destination = sb.0.join("destination");
    fs::create_dir(&destination).unwrap();
    let origin = fs::canonicalize(file.parent().unwrap()).unwrap();
    run(&FileOp::Delete {
        paths: vec![file.clone()],
        recycle: true,
    });
    let items = crate::windows::recycle::list()
        .unwrap()
        .into_iter()
        .filter(|item| {
            item.name == "example.txt"
                && fs::canonicalize(&item.from).as_ref().ok() == Some(&origin)
        })
        .collect::<Vec<_>>();
    assert_eq!(items.len(), 1);
    let ids = super::recycle_ids(&items);
    let item = &items[0];
    let back = Undo::PutBack(vec![PutBack {
        now: item.now.clone(),
        parent: destination.clone(),
        name: item.name.clone(),
    }]);
    assert_eq!(
        undo(&back, None, true).map_err(|e| e.to_string()),
        Ok(OpOutcome::Done)
    );
    assert_eq!(
        fs::read_to_string(destination.join("example.txt")).unwrap(),
        "example"
    );
    assert!(!file.exists() && !Path::new(&item.now).exists());
    let ids = ids.unwrap();
    assert!(!ids.folder.is_empty());
    assert_eq!(ids.children.len(), 1);
    assert!(!ids.children[0].is_empty());
}

#[test]
fn creation_proof_rejects_replacements_edits_and_nonempty_folders() {
    let sb = Sandbox::new("creation-proof");
    let create = |op| {
        let p = Arc::new(crate::types::OpProgress::default());
        let (result, _) = tracked_with(op, &p);
        assert!(matches!(result, Ok(OpOutcome::Done)), "{result:?}");
        *p.created.get().unwrap()
    };
    let untouched = |path: &std::path::Path, stamp| {
        crate::windows::creation::unchanged(path, &crate::windows::creation::single(path, stamp))
    };
    let file = sb.0.join("draft");
    let stamp = create(FileOp::NewFile {
        parent: sb.0.clone(),
        name: "draft".into(),
    });
    assert!(untouched(&file, stamp));
    fs::rename(&file, sb.0.join("old")).unwrap();
    fs::write(&file, b"").unwrap();
    assert!(!untouched(&file, stamp));
    assert!(untouched(&sb.0.join("old"), stamp));
    fs::write(sb.0.join("old"), "important").unwrap();
    assert!(!untouched(&sb.0.join("old"), stamp));
    let folder = sb.0.join("folder");
    let stamp = create(FileOp::NewFolder {
        parent: sb.0.clone(),
        name: "folder".into(),
    });
    assert!(untouched(&folder, stamp));
    fs::write(folder.join("keep"), b"data").unwrap();
    assert!(!untouched(&folder, stamp));
    assert_eq!(fs::read(folder.join("keep")).unwrap(), b"data");
}

#[test]
fn shell_rechecks_creation_at_delete_time() {
    let sb = Sandbox::new("guarded-recycle");
    let path = sb.file("original", "");
    let expected = crate::windows::creation::snapshot(&path).unwrap();
    let step = Undo::Remove(vec![path.clone()]);
    fs::rename(&path, sb.0.join("aside")).unwrap();
    fs::write(&path, b"replacement").unwrap();
    let progress = Arc::new(crate::types::OpProgress::default());
    progress
        .undo_creation
        .set(crate::windows::creation::single(&path, expected))
        .unwrap();
    let _ = undo_tracked(&step, None, &progress);
    assert!(progress.undo_changed.load(Ordering::Acquire));
    assert_eq!(fs::read(&path).unwrap(), b"replacement");
    let progress = Arc::new(crate::types::OpProgress::default());
    progress
        .undo_creation
        .set(crate::windows::creation::single(
            &path,
            crate::windows::creation::snapshot(&path).unwrap(),
        ))
        .unwrap();
    assert!(matches!(
        undo_tracked(&step, None, &progress),
        Ok(OpOutcome::Done)
    ));
    assert!(!path.exists());
    sb.purge_own_recycled();
}

#[test]
fn cancelled_creation_never_reaches_the_shell() {
    let sb = Sandbox::new("cancel-create");
    let progress = Arc::new(crate::types::OpProgress::default());
    progress.cancel.store(true, Ordering::Release);
    let (result, undo) = tracked_with(
        FileOp::NewFolder {
            parent: sb.0.clone(),
            name: "unused".into(),
        },
        &progress,
    );
    assert!(matches!(result, Ok(OpOutcome::Cancelled)));
    assert!(undo.is_none());
    assert!(!sb.0.join("unused").exists());
}

#[test]
fn only_drive_root_items_use_this_pc() {
    let parse = |s: &str| super::in_this_pc(Path::new(s));
    assert_eq!(
        parse(r"E:\big file.iso"),
        Some(std::ffi::OsString::from(
            r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\E:\big file.iso"
        ))
    );
    for path in [
        r"E:\",
        r"E:relative",
        r"E:\folder\file",
        r"\\server\share\file",
        r"\\?\E:\file",
    ] {
        assert_eq!(parse(path), None);
    }
}
