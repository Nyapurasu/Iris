//! GPUI tests for extracting a password-protected archive (#346): the dialog it asks with, a
//! wrong password, cancelling, and the folder and operation center left behind.

use super::screen::{self, Screen};
use super::*;
use std::io::Read as _;

/// A real folder under %TEMP% (extraction writes to disk) with `secret.zip`: AES-256, password
/// "secret", holding `a.txt`. Made by 7-Zip: tests never encrypt anything, since anti-ransomware
/// tools quarantine a test process that does.
/// The guard deletes the folder when dropped.
fn sandbox_with_secret(tag: &str) -> (PathBuf, tempfile::TempDir) {
    let guard = tempfile::Builder::new()
        .prefix(&format!("arke-archive-password-{tag}-"))
        .tempdir()
        .unwrap();
    let sandbox = guard.path().to_path_buf();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(r"..\archive-component\src\engine\tests\fixtures\aes.zip");
    std::fs::copy(fixture, sandbox.join("secret.zip")).unwrap();
    (sandbox, guard)
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    sandbox: &Path,
) -> (
    Entity<Workspace>,
    Entity<Explorer>,
    &'a mut VisualTestContext,
) {
    let fs = FakeFs::new();
    fs.insert_dir(sandbox, vec![file("secret.zip", 300)]);
    let dir = sandbox.to_string_lossy().into_owned();
    let (ws, cx) = setup_workspace(cx, fs, &dir);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(&dir));
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
    screen::connect(cx);
    (ws, view, cx)
}

fn dialog(
    ws: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Option<Entity<crate::archive_password::ArchivePasswordDialog>> {
    ws.update(cx, |ws, _| ws.archive_password_for_test())
}

/// Waits for the extraction to end and the dialog to be open or closed (`open`).
fn wait_dialog(
    ws: &Entity<Workspace>,
    view: &Entity<Explorer>,
    cx: &mut VisualTestContext,
    open: bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        let idle = view.update(cx, |v, _| v.archives.jobs.is_empty());
        if idle && dialog(ws, cx).is_some() == open {
            return;
        }
        assert!(Instant::now() < deadline, "dialog open: {open}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Types `password` into the dialog's field, which has the keyboard, and presses Enter.
fn enter(ws: &Entity<Workspace>, cx: &mut VisualTestContext, password: &str) {
    assert!(dialog(ws, cx).is_some(), "dialog open");
    cx.simulate_input(password);
    cx.simulate_keystrokes("enter");
}

/// Whether the dialog says the last password didn't open the archive.
fn says_wrong(cx: &mut VisualTestContext) -> bool {
    Screen::read(cx)
        .find(&t!("archive_password.wrong"))
        .is_some()
}

fn file_row_visible(cx: &mut VisualTestContext, name: &str) -> bool {
    Screen::read(cx).with_role("ListBoxOption").any(|row| {
        row.label() == name
            || row
                .label()
                .strip_prefix(name)
                .is_some_and(|details| details.starts_with(", "))
    })
}

fn double_click_archive_row(cx: &mut VisualTestContext) {
    let position = cx
        .debug_bounds("archive-member-0")
        .expect("archive row")
        .center();
    for count in [1, 2] {
        cx.simulate_event(gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position,
            modifiers: gpui::Modifiers::default(),
            click_count: count,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position,
            modifiers: gpui::Modifiers::default(),
            click_count: count,
        });
        cx.run_until_parked();
    }
}

#[gpui::test]
fn archive_address_search_and_selected_deletion(cx: &mut TestAppContext) {
    let (sandbox, _guard) = sandbox_with_secret("address-delete");
    let archive = sandbox.join("browse.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    for name in ["docs/report.txt", "other/report.txt", "docs/remaining.txt"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
    }
    zip.finish().unwrap();
    let fs = FakeFs::new();
    fs.insert_dir(&sandbox, vec![file("browse.zip", 300)]);
    let dir = sandbox.to_string_lossy();
    let (ws, cx) = setup_workspace(cx, fs, &dir);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(&dir));
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
    screen::connect(cx);
    cx.simulate_keystrokes("ctrl-l ctrl-a");
    cx.simulate_input(&archive.join("docs").to_string_lossy());
    cx.simulate_keystrokes("enter");
    let deadline = Instant::now() + Duration::from_secs(15);
    while !file_row_visible(cx, "remaining.txt") {
        assert!(
            Instant::now() < deadline,
            "ordinary address bar opens an archive folder"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    click_drawn(cx, "archive-member-0");
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input("report");
    cx.simulate_keystrokes("enter");
    while !file_row_visible(cx, "other/report.txt") {
        assert!(
            Instant::now() < deadline,
            "search includes other archive folders"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(file_row_visible(cx, "docs/report.txt"));
    assert!(!file_row_visible(cx, "remaining.txt"));
    cx.simulate_keystrokes("alt-left");
    assert!(file_row_visible(cx, "remaining.txt"));
    assert_eq!(
        Screen::read(cx)
            .with_role("ListBoxOption")
            .filter(|row| row.selected() == Some(true))
            .count(),
        1
    );
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input("report");
    cx.simulate_keystrokes("enter");
    while !file_row_visible(cx, "other/report.txt") {
        assert!(
            Instant::now() < deadline,
            "archive search reopens from the original folder"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    click_drawn(cx, "archive-member-0");
    cx.simulate_keystrokes("shift-f10");
    assert!(Screen::read(cx).find(&t!("menu.delete")).is_some());
    cx.simulate_keystrokes("home down down down enter");
    assert_eq!(
        Screen::read(cx)
            .named(&t!("archive.confirm_delete", count = 1))
            .description(),
        t!("archive.confirm_delete_body").as_ref()
    );
    screen::click(cx, &t!("menu.delete"));
    loop {
        if let Ok(mut zip) = std::fs::File::open(&archive)
            .map_err(zip::result::ZipError::from)
            .and_then(zip::ZipArchive::new)
            && zip.by_name("docs/report.txt").is_err()
        {
            assert!(zip.by_name("other/report.txt").is_ok());
            assert!(zip.by_name("docs/remaining.txt").is_ok());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "only the selected search result was deleted"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn archive_search_can_open_computer_results_without_leaving_the_archive(cx: &mut TestAppContext) {
    use crate::global_search::{GlobalSearch, Roots};

    let (sandbox, _guard) = sandbox_with_secret("search-scopes");
    let archive = sandbox.join("browse.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    zip.start_file(
        "report-in-archive.txt",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.finish().unwrap();
    let fs = FakeFs::new();
    let external = PathBuf::from(r"C:\outside-archive");
    fs.insert_dir(&sandbox, vec![file("browse.zip", 300)]);
    fs.insert_dir(&external, vec![file("report-on-disk.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, Arc::clone(&fs), &sandbox.to_string_lossy());
    let archive_view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(
        cx,
        &archive_view,
        "load",
        loaded(&sandbox.to_string_lossy()),
    );
    cx.update(|_, cx| {
        GlobalSearch::init(
            fs,
            Arc::new(FakeShell::default()),
            Roots::Fixed(vec![external]),
            None,
            cx,
        );
        GlobalSearch::enable(cx);
    });
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
    screen::connect(cx);
    archive_view.update(cx, |_, cx| {
        cx.emit(crate::explorer::ExplorerEvent::OpenArchive(archive));
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    while !file_row_visible(cx, "report-in-archive.txt") {
        assert!(Instant::now() < deadline, "archive loaded");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input("report");
    cx.simulate_keystrokes("enter");
    while !file_row_visible(cx, "report-in-archive.txt") {
        assert!(
            Instant::now() < deadline,
            "archive search found its own member"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!file_row_visible(cx, "report-on-disk.txt"));
    assert!(Screen::read(cx).find(&t!("scope.widen_computer")).is_some());
    cx.simulate_keystrokes("ctrl-k");
    let desktop = ws.update(cx, |ws, _| ws.active_view().clone());
    assert_ne!(desktop.entity_id(), archive_view.entity_id());
    assert_eq!(desktop.update(cx, |v, _| v.query.clone()), "report");
    while !file_row_visible(cx, "report-on-disk.txt") {
        assert!(
            Instant::now() < deadline,
            "ordinary search found an indexed file outside the archive"
        );
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    assert!(
        file_row_visible(cx, "report-in-archive.txt"),
        "original archive results remain open"
    );
    assert!(!file_row_visible(cx, "report-on-disk.txt"));
    screen::click(cx, &t!("scope.widen_computer"));
    let from_button = ws.update(cx, |ws, _| ws.active_view().clone());
    assert_ne!(from_button.entity_id(), archive_view.entity_id());
    assert_eq!(from_button.update(cx, |v, _| v.query.clone()), "report");
}

#[gpui::test]
fn read_only_archive_uses_dialogs_for_delete_and_edited_copy(cx: &mut TestAppContext) {
    let (sandbox, _guard) = sandbox_with_secret("read-only");
    let archive = sandbox.join("browse.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    zip.start_file("note.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    std::io::Write::write_all(&mut zip, b"original").unwrap();
    zip.finish().unwrap();
    let mut permissions = std::fs::metadata(&archive).unwrap().permissions();
    let original = permissions.clone();
    permissions.set_readonly(true);
    std::fs::set_permissions(&archive, permissions).unwrap();
    let fs = FakeFs::new();
    fs.insert_dir(&sandbox, vec![file("browse.zip", 300)]);
    let dir = sandbox.to_string_lossy();
    let shell = Arc::new(FakeShell::default());
    let (ws, cx) = setup_workspace_with(cx, fs, std::sync::Arc::clone(&shell), &dir);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(&dir));
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
    screen::connect(cx);
    view.update(cx, |_, cx| {
        cx.emit(crate::explorer::ExplorerEvent::OpenArchive(archive.clone()));
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    while !file_row_visible(cx, "note.txt") {
        assert!(Instant::now() < deadline);
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    click_drawn(cx, "archive-member-0");
    cx.simulate_keystrokes("shift-f10");
    assert!(Screen::read(cx).find(&t!("menu.delete")).is_some());
    cx.simulate_keystrokes("home down down down enter");
    assert_eq!(
        Screen::read(cx)
            .named(&t!("archive.cannot_update"))
            .description(),
        t!("archive.read_only_file").as_ref()
    );
    cx.simulate_keystrokes("escape");
    double_click_archive_row(cx);
    let opened = loop {
        let opened_path = shell.opened.lock().first().cloned();
        if let Some(path) = opened_path {
            break path;
        }
        assert!(Instant::now() < deadline);
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    };
    std::fs::write(&opened, b"changed").unwrap();
    while Screen::read(cx)
        .find(&t!("archive.cannot_update"))
        .is_none()
    {
        assert!(
            Instant::now() < deadline,
            "edited read-only copy shows a dialog"
        );
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(Screen::read(cx).find(&t!("menu.copy_path")).is_some());
    assert_eq!(std::fs::read(&opened).unwrap(), b"changed");
    std::fs::set_permissions(&archive, original).unwrap();
    assert!(archive.is_file());
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "exercises one interaction with shared fixtures"
)]
fn archive_browser_navigates_members_in_folder_views(cx: &mut TestAppContext) {
    use std::io::Write as _;
    let (sandbox, _guard) = sandbox_with_secret("views");
    let archive = sandbox.join("browse.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
    zip.start_file("docs/readme.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"archive member").unwrap();
    zip.start_file("docs/second.txt", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.finish().unwrap();
    let shell = Arc::new(FakeShell::default());
    let fs = FakeFs::new();
    fs.insert_dir(&sandbox, vec![file("browse.zip", 300)]);
    let dir = sandbox.to_string_lossy();
    let (ws, cx) = setup_workspace_with(cx, fs, std::sync::Arc::clone(&shell), &dir);
    let opener = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &opener, "load", loaded(&dir));
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(900.)));
    screen::connect(cx);
    opener.update(cx, |_, cx| {
        cx.emit(crate::explorer::ExplorerEvent::OpenArchive(archive));
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    while !file_row_visible(cx, "docs") {
        assert!(Instant::now() < deadline, "implicit folder visible");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        ws.update(cx, |ws, _| ws.active_view().entity_id()),
        opener.entity_id()
    );
    assert!(cx.debug_bounds("file-list").is_some());
    let parent_deadline = Instant::now() + Duration::from_secs(10);
    while cx.debug_bounds("parent-row-0").is_none() {
        assert!(
            Instant::now() < parent_deadline,
            "outer folder is visible at archive root"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    double_click_archive_row(cx);
    assert!(file_row_visible(cx, "readme.txt"));
    assert!(cx.debug_bounds("parent-row-0").is_some());
    click_drawn(cx, "archive-crumb-0");
    assert!(file_row_visible(cx, "docs"));
    cx.simulate_keystrokes("ctrl-l");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("docs");
    cx.simulate_keystrokes("enter");
    assert!(file_row_visible(cx, "readme.txt"));
    cx.simulate_keystrokes("ctrl-shift-6");
    cx.run_until_parked();
    let first = cx.debug_bounds("archive-member-0").unwrap();
    let empty = gpui::point(first.center().x, first.center().y + first.size.height * 3.);
    cx.simulate_mouse_down(empty, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_move(
        first.center(),
        Some(gpui::MouseButton::Left),
        gpui::Modifiers::none(),
    );
    cx.simulate_mouse_up(
        first.center(),
        gpui::MouseButton::Left,
        gpui::Modifiers::none(),
    );
    assert_eq!(
        Screen::read(cx)
            .with_role("ListBoxOption")
            .filter(|r| r.selected() == Some(true))
            .count(),
        2
    );
    cx.simulate_click(first.center(), gpui::Modifiers::none());
    cx.simulate_keystrokes("shift-f10");
    assert!(Screen::read(cx).find(&t!("menu.copy")).is_some());
    assert!(
        Screen::read(cx)
            .find(&t!("archive.extract_selected"))
            .is_some()
    );
    cx.simulate_keystrokes("home down enter");
    assert!(Screen::read(cx).find(&t!("archive.destination")).is_some());
    let selected_dest = sandbox.join("selected only");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(&selected_dest.to_string_lossy());
    cx.simulate_keystrokes("enter");
    while !selected_dest.join("docs/readme.txt").is_file() {
        assert!(Instant::now() < deadline, "selection extracted");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!selected_dest.join("docs/second.txt").exists());
    cx.simulate_keystrokes("escape");
    cx.simulate_keystrokes("ctrl-a");
    cx.run_until_parked();
    assert_eq!(
        Screen::read(cx)
            .with_role("ListBoxOption")
            .filter(|row| row.selected() == Some(true))
            .count(),
        2
    );
    double_click_archive_row(cx);
    loop {
        let opened_path = shell.opened.lock().first().cloned();
        if let Some(path) = opened_path {
            assert_eq!(std::fs::read(&path).unwrap(), b"archive member");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "double click opened the selected member"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    // Saving under an Office-style lock must not prompt until that lock is gone.
    let staged_path = shell.opened.lock()[0].clone();
    let lock = staged_path.with_file_name("~$readme.txt");
    let sample = |cx: &mut VisualTestContext| {
        for _ in 0..4 {
            cx.executor().advance_clock(Duration::from_secs(2));
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    // Opening can briefly lock the file, release it unchanged and reopen it to edit.
    let temporary_lock = {
        use std::os::windows::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&staged_path)
            .unwrap()
    };
    sample(cx);
    drop(temporary_lock);
    sample(cx);
    assert!(
        staged_path.is_file(),
        "a short launch lock must not end the session"
    );
    // A different tab may be active when the editor closes. A harmless reader can
    // still have the file open even after the application releases its write handle.
    ws.update_in(cx, |ws, window, cx| {
        ws.open_tab(sandbox.clone(), 1, true, window, cx);
    });
    let other = ws.update(cx, |ws, _| ws.active_view().entity_id());
    assert_ne!(other, opener.entity_id());
    std::fs::write(&lock, "owner").unwrap();
    std::fs::write(&staged_path, "edited in the app").unwrap();
    let reader = std::fs::File::open(&staged_path).unwrap();
    sample(cx);
    assert!(Screen::read(cx).find(&t!("archive.update")).is_none());
    std::fs::remove_file(lock).unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while Screen::read(cx).find(&t!("archive.update")).is_none() {
        assert!(Instant::now() < deadline, "closed edit prompts for update");
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(reader);
    screen::click(cx, &t!("archive.update"));
    assert_eq!(ws.update(cx, |ws, _| ws.active_view().entity_id()), other);
    ws.update_in(cx, |ws, window, cx| ws.activate(0, window, cx));
    assert_eq!(
        ws.update(cx, |ws, _| ws.active_view().entity_id()),
        opener.entity_id()
    );
    loop {
        let updated = std::fs::File::open(sandbox.join("browse.zip"))
            .ok()
            .and_then(|file| zip::ZipArchive::new(file).ok())
            .and_then(|mut zip| {
                let mut text = String::new();
                zip.by_name("docs/readme.txt")
                    .ok()?
                    .read_to_string(&mut text)
                    .ok()?;
                Some(text)
            });
        if updated.as_deref() == Some("edited in the app") {
            break;
        }
        assert!(Instant::now() < deadline, "approved edit was written back");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    while staged_path.exists() {
        assert!(
            Instant::now() < deadline,
            "successful writeback removes the editor copy"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    while !file_row_visible(cx, "readme.txt") {
        assert!(Instant::now() < deadline);
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    click_drawn(cx, "view-options");
    for (mode_button, selector) in [
        ("vo-icons", "tile-visual-0"),
        ("vo-columns", "parent-row-0"),
        ("vo-details", "archive-member-0"),
    ] {
        click_drawn(cx, mode_button);
        // Returning to Columns opens the outer folder in the background.
        wait_screen(cx, selector, |cx| cx.debug_bounds(selector).is_some());
        assert!(file_row_visible(cx, "readme.txt"));
    }
    cx.simulate_keystrokes("escape");
    click_drawn(cx, "archive-encoding");
    let picker = cx.debug_bounds("archive-encoding").unwrap();
    let choices = cx
        .debug_bounds("archive-encoding-options")
        .expect("encoding menu");
    assert!(choices.top() < picker.top());
    screen::click(cx, "UTF-8");
    assert!(Screen::read(cx).find("UTF-8").is_some());
    screen::click(cx, &t!("nav.up"));
    wait_screen(cx, "parent archive directory", |cx| {
        file_row_visible(cx, "docs")
    });
    assert!(!file_row_visible(cx, "readme.txt"));
    assert!(!sandbox.join("docs").exists());
    cx.simulate_keystrokes("alt-left");
    wait_screen(cx, "previous archive directory", |cx| {
        file_row_visible(cx, "readme.txt")
    });
    let stroke = |cx: &mut VisualTestContext, dx: f32| {
        let row = cx.debug_bounds("archive-member-0").unwrap();
        let from = row.center() + gpui::point(gpui::px(40.), row.size.height * 4.);
        let to = from + gpui::point(gpui::px(dx), gpui::px(0.));
        cx.simulate_mouse_down(from, gpui::MouseButton::Right, gpui::Modifiers::none());
        cx.simulate_mouse_move(to, Some(gpui::MouseButton::Right), gpui::Modifiers::none());
        cx.simulate_mouse_up(to, gpui::MouseButton::Right, gpui::Modifiers::none());
        cx.run_until_parked();
    };
    stroke(cx, -115.);
    wait_screen(cx, "right-button forward follows history", |cx| {
        file_row_visible(cx, "docs")
    });
    stroke(cx, 115.);
    wait_screen(cx, "right-button back follows history", |cx| {
        file_row_visible(cx, "readme.txt")
    });
    for _ in 0..4 {
        cx.simulate_keystrokes("alt-left");
        cx.run_until_parked();
        if cx.debug_bounds("archive-extract").is_none() {
            break;
        }
    }
    assert!(cx.debug_bounds("archive-extract").is_none());
    assert_eq!(
        ws.update(cx, |ws, _| ws.active_view().entity_id()),
        opener.entity_id()
    );
    assert!(file_row_visible(cx, "browse.zip"));
    cx.simulate_keystrokes("alt-right");
    wait_screen(cx, "forward restores the archive directory", |cx| {
        file_row_visible(cx, "docs")
    });
}

#[gpui::test]
fn archive_removes_unchanged_and_discarded_editor_copies(cx: &mut TestAppContext) {
    let (sandbox, _guard) = sandbox_with_secret("edit-cleanup");
    let archive = sandbox.join("cleanup.zip");
    {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        zip.start_file("doc.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"original").unwrap();
        zip.finish().unwrap();
    }
    let shell = Arc::new(FakeShell::default());
    let fs = FakeFs::new();
    fs.insert_dir(&sandbox, vec![file("cleanup.zip", 100)]);
    let (ws, cx) = setup_workspace_with(
        cx,
        fs,
        std::sync::Arc::clone(&shell),
        &sandbox.to_string_lossy(),
    );
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(&sandbox.to_string_lossy()));
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(850.)));
    screen::connect(cx);
    view.update(cx, |_, cx| {
        cx.emit(crate::explorer::ExplorerEvent::OpenArchive(archive.clone()));
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    let tick = |cx: &mut VisualTestContext| {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    };
    while !file_row_visible(cx, "doc.txt") {
        assert!(Instant::now() < deadline);
        tick(cx);
    }
    for (index, modified) in [false, true, false].into_iter().enumerate() {
        double_click_archive_row(cx);
        let path = loop {
            let opened_path = shell.opened.lock().get(index).cloned();
            if let Some(path) = opened_path {
                break path;
            }
            assert!(Instant::now() < deadline);
            tick(cx);
        };
        let marker = path.with_file_name("~$doc.txt");
        std::fs::write(&marker, "editor").unwrap();
        if modified {
            std::fs::write(&path, "discard these edits").unwrap();
        }
        for _ in 0..6 {
            tick(cx);
        }
        assert!(path.is_file(), "copy survives while the document is open");
        if index == 2 {
            ws.update_in(cx, |ws, window, cx| {
                ws.open_tab(sandbox.clone(), 1, true, window, cx);
                ws.close_tab(0, window, cx);
            });
            assert!(
                path.exists(),
                "closing Iris’s archive tab leaves the open document alone"
            );
        }
        std::fs::remove_file(marker).unwrap();
        if modified {
            loop {
                if Screen::read(cx).find(&t!("archive.discard_copy")).is_some() {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "modified copy prompts before removal"
                );
                tick(cx);
            }
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
            assert!(Screen::read(cx).find(&t!("archive.discard_copy")).is_some());
            assert_eq!(std::fs::read(&path).unwrap(), b"discard these edits");
            screen::click(cx, &t!("archive.discard_copy"));
        }
        while path.exists() {
            assert!(Instant::now() < deadline, "closed copy is removed");
            tick(cx);
        }
        assert!(
            !path.parent().unwrap().exists(),
            "empty private directory is removed"
        );
        assert!(Screen::read(cx).find(&t!("archive.update")).is_none());
    }
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
    let mut text = String::new();
    zip.by_name("doc.txt")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert_eq!(text, "original");
}

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "exercises one interaction with shared fixtures"
)]
fn archive_drop_confirms_before_writing_and_targets_the_folder_row(cx: &mut TestAppContext) {
    use gpui::{ExternalPaths, FileDropEvent};
    let (sandbox, _guard) = sandbox_with_secret("archive-drop-add");
    let path = sandbox.join("edit.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    zip.add_directory("docs/", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.finish().unwrap();
    let original = std::fs::read(&path).unwrap();
    let input = sandbox.join("added.txt");
    std::fs::write(&input, b"confirmed").unwrap();
    let shell = Arc::new(FakeShell::default());
    let fs = FakeFs::new();
    fs.insert_dir(&sandbox, vec![file("edit.zip", 100), file("added.txt", 9)]);
    let dir = sandbox.to_string_lossy();
    let (ws, cx) = setup_workspace_with(cx, fs, std::sync::Arc::clone(&shell), &dir);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(&dir));
    screen::connect(cx);
    view.update(cx, |_, cx| {
        cx.emit(crate::explorer::ExplorerEvent::OpenArchive(path.clone()));
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(850.)));
    while !file_row_visible(cx, "docs") {
        assert!(Instant::now() < deadline);
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    click_drawn(cx, "archive-split");
    assert!(cx.debug_bounds("pane-gutter").is_some());
    assert_ne!(
        ws.update(cx, |ws, _| ws.active_view().entity_id()),
        view.entity_id()
    );
    assert!(cx.debug_bounds("archive-extract").is_some());
    for cancel in [true, false] {
        let position = cx.debug_bounds("archive-member-0").unwrap().center();
        cx.simulate_event(FileDropEvent::Entered {
            position,
            paths: ExternalPaths(vec![input.clone()].into()),
        });
        cx.simulate_event(FileDropEvent::Pending { position });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("archive-drop-hint").is_some(),
            "archive destination shown beside the cursor"
        );
        cx.simulate_event(FileDropEvent::Submit { position });
        cx.run_until_parked();
        assert_eq!(std::fs::read(&path).unwrap(), original);
        if cancel {
            screen::click(cx, &t!("confirm.cancel"));
        } else {
            screen::click(cx, &t!("archive.add"));
        }
    }
    loop {
        if let Ok(file) = std::fs::File::open(&path)
            && let Ok(mut zip) = zip::ZipArchive::new(file)
            && zip.by_name("docs/added.txt").is_ok()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "file added under the folder accepting the drop"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(std::fs::read(&input).unwrap(), b"confirmed");
    wait_screen(cx, "archive refreshed after the write", |cx| {
        Screen::read(cx)
            .with_role("Button")
            .any(|node| node.label() == t!("op.extract") && node.json()["aria"]["disabled"] != true)
    });
    // The archive's file drag extracts to the real directory behind the fixed left column.
    let from = cx.debug_bounds("archive-member-0").unwrap().center();
    let outer = cx.debug_bounds("parent-column").unwrap();
    let to = gpui::point(outer.center().x, outer.bottom() - gpui::px(20.));
    let modifiers = gpui::Modifiers::none();
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, modifiers);
    cx.simulate_mouse_move(
        from + gpui::point(gpui::px(30.), gpui::px(4.)),
        Some(gpui::MouseButton::Left),
        modifiers,
    );
    assert!(
        cx.update(|_, cx| cx.has_active_drag()),
        "archive drag started"
    );
    cx.simulate_mouse_move(to, Some(gpui::MouseButton::Left), modifiers);
    cx.simulate_mouse_move(
        to - gpui::point(gpui::px(1.), gpui::px(2.)),
        Some(gpui::MouseButton::Left),
        modifiers,
    );
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("archive-drop-hint").is_some(),
        "extraction destination appears"
    );
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, modifiers);
    loop {
        if let Some(crate::shell::FileOp::Copy { sources, dest }) = shell.ops().first() {
            assert_eq!(dest, &sandbox);
            assert_eq!(
                std::fs::read(sources[0].join("added.txt")).unwrap(),
                b"confirmed"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "archive selection extracted for transfer to the outer folder"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn archive_browser_unlocks_7z_names_before_browsing(cx: &mut TestAppContext) {
    let (sandbox, _guard) = sandbox_with_secret("headers");
    let archive = sandbox.join("locked.7z");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../archive-component/src/engine/tests/fixtures/aes.7z");
    std::fs::copy(fixture, &archive).unwrap();
    let (_, opener, cx) = open(cx, &sandbox);
    opener.update(cx, |_, cx| {
        cx.emit(crate::explorer::ExplorerEvent::OpenArchive(archive));
    });
    let wait_for = |cx: &mut VisualTestContext, name: &str| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Screen::read(cx).find(name).is_none() && !file_row_visible(cx, name) {
            if Instant::now() >= deadline {
                Screen::read(cx).named(name);
            }
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait_for(cx, &t!("archive_password.title"));
    assert_eq!(
        Screen::read(cx)
            .named(&t!("archive_password.title"))
            .description(),
        t!("archive_password.member_intro", name = "locked.7z")
    );
    assert!(!file_row_visible(cx, "a.txt"));
    cx.simulate_input("wrong");
    cx.simulate_keystrokes("enter");
    wait_for(cx, &t!("archive_password.wrong"));
    cx.simulate_input("secret");
    cx.simulate_keystrokes("enter");
    wait_for(cx, "a.txt");
    screen::click(cx, &t!("op.extract"));
    cx.simulate_keystrokes("enter");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !std::fs::read_to_string(sandbox.join("locked/a.txt"))
        .is_ok_and(|s| s.starts_with("Arke reads"))
    {
        assert!(
            Instant::now() < deadline,
            "unlocked archive extracts without asking again"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn archive_toolbar_extract_keeps_the_chosen_folder_through_password_retry(cx: &mut TestAppContext) {
    let (sandbox, _guard) = sandbox_with_secret("browser");
    let (ws, opener, cx) = open(cx, &sandbox);
    let archive = sandbox.join("secret.zip");
    opener.update(cx, |_, cx| {
        cx.emit(crate::explorer::ExplorerEvent::OpenArchive(archive));
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    while !file_row_visible(cx, "a.txt") {
        assert!(Instant::now() < deadline, "archive member visible");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |s, cx| {
            s.update(
                |st| st.tab_layout = crate::settings::TabLayout::Vertical,
                cx,
            );
        });
    });
    cx.run_until_parked();
    let at = cx.debug_bounds("archive-extract").unwrap().center();
    assert_eq!(
        cx.update(|window, _| window.window_control_at_for_test(at)),
        Some(gpui::WindowControlArea::Client)
    );
    click_drawn(cx, "archive-extract");
    assert!(Screen::read(cx).find(&t!("archive.destination")).is_some());
    let output = sandbox.join("chosen output");
    std::fs::create_dir(&output).unwrap();
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(&output.to_string_lossy());
    cx.simulate_keystrokes("enter");
    wait_dialog(&ws, &view, cx, true);
    enter(&ws, cx, "guess");
    wait_dialog(&ws, &view, cx, true);
    assert!(says_wrong(cx));
    assert!(output.is_dir());
    assert!(!output.join("a.txt").exists());
    enter(&ws, cx, "secret");
    wait_dialog(&ws, &view, cx, false);
    assert!(
        std::fs::read_to_string(output.join("a.txt"))
            .unwrap()
            .starts_with("Arke reads this back unchanged.")
    );
    assert!(!sandbox.join("secret").exists());
}

#[gpui::test]
fn a_protected_zip_asks_for_its_password(cx: &mut TestAppContext) {
    let (sandbox, _guard) = sandbox_with_secret("asks");
    let (ws, view, cx) = open(cx, &sandbox);

    right_click(&view, cx, Some(0));
    run_command(&view, cx, MenuCommand::ExtractToFolder);
    wait_dialog(&ws, &view, cx, true);
    // Asking isn't an error, and the folder made for it is gone until it has something in it.
    assert_eq!(view.update(cx, |v, _| v.error.clone()), None);
    assert!(!sandbox.join("secret").exists());
    assert!(!says_wrong(cx));

    // A wrong password: asked again, saying so, with nothing written.
    enter(&ws, cx, "guess");
    let deadline = Instant::now() + Duration::from_secs(20);
    while dialog(&ws, cx).is_none() || !says_wrong(cx) {
        assert!(
            Instant::now() < deadline,
            "asked again, saying it was wrong"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!sandbox.join("secret").exists());
    // Without the opening motion: it reads as the same dialog staying open.
    assert!(
        !dialog(&ws, cx)
            .unwrap()
            .update(cx, |d, _| d.appears_for_test())
    );

    // The right one extracts into the folder, selected, as one job in the operation center.
    enter(&ws, cx, "secret");
    wait_until(cx, &view, "extracted", |v| {
        v.archives.jobs.is_empty() && v.selection.contains("secret")
    });
    assert!(dialog(&ws, cx).is_none());
    let text = std::fs::read_to_string(sandbox.join("secret").join("a.txt")).unwrap();
    assert!(text.starts_with("Arke reads this back unchanged."));
    let jobs = finished_jobs(cx);
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert!(jobs[0].1, "{jobs:?}");
}

#[gpui::test]
fn cancelling_the_password_extracts_nothing(cx: &mut TestAppContext) {
    let (sandbox, _guard) = sandbox_with_secret("cancel");
    let (ws, view, cx) = open(cx, &sandbox);

    right_click(&view, cx, Some(0));
    run_command(&view, cx, MenuCommand::ExtractHere);
    wait_dialog(&ws, &view, cx, true);
    cx.dispatch_action(crate::archive_password::ArchivePasswordCancel);
    wait_dialog(&ws, &view, cx, false);
    assert!(!sandbox.join("a.txt").exists());
    assert_eq!(view.update(cx, |v, _| v.error.clone()), None);
    assert!(finished_jobs(cx).is_empty());
}

/// #341: compressed in a way Iris can't read (WavPack here), the error offers the app Windows has
/// for the archive, and the new folder made for it isn't left behind.
#[gpui::test]
fn an_archive_arke_cant_read_offers_the_default_app(cx: &mut TestAppContext) {
    use std::io::Write as _;
    let tmp_dir = tempfile::tempdir().unwrap();
    let sandbox = tmp_dir.path().to_path_buf();
    let path = sandbox.join("audio.zip");
    {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("a.txt", stored).unwrap();
        zip.write_all(b"track").unwrap();
        zip.finish().unwrap();
    }
    // WavPack (97) in the local and central headers.
    let mut bytes = std::fs::read(&path).unwrap();
    for (signature, method_at) in [(0x0403_4b50_u32, 8), (0x0201_4b50, 10)] {
        let at = bytes
            .windows(4)
            .position(|w| w == signature.to_le_bytes())
            .unwrap();
        bytes[at + method_at..at + method_at + 2].copy_from_slice(&97u16.to_le_bytes());
    }
    std::fs::write(&path, bytes).unwrap();

    let fs = FakeFs::new();
    fs.insert_dir(&sandbox, vec![file("audio.zip", 100)]);
    let shell = Arc::new(FakeShell::default());
    let dir = sandbox.to_string_lossy().into_owned();
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), &dir);
    wait_until(cx, &view, "load", loaded(&dir));
    right_click(&view, cx, Some(0));
    run_command(&view, cx, MenuCommand::ExtractToFolder);
    wait_until(cx, &view, "failed", |v| {
        v.archives.jobs.is_empty() && v.error.is_some()
    });
    assert_eq!(
        view.update(cx, |v, _| v.error_action.clone()),
        Some(crate::explorer::ErrorAction::OpenDefault(path.clone()))
    );
    assert!(!sandbox.join("audio").exists(), "no empty folder is left");
    cx.update(|window, cx| view.update(cx, |v, cx| v.run_error_action(window, cx)));
    let deadline = Instant::now() + Duration::from_secs(20);
    while !shell.opened.lock().contains(&path) {
        assert!(Instant::now() < deadline, "opened with the default app");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
}
