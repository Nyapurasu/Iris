//! GPUI tests for how a toast lays out its message and buttons: a message too long to sit beside
//! its buttons gets the toast's whole width with the buttons on a line below, and a short notice
//! keeps its buttons beside it on one line. It also checks consecutive transfer progress.

use gpui::{Bounds, Pixels, px};

use super::*;

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} should be drawn"))
}

/// The error for an archive Iris can't read has two buttons, which used to share the message's
/// row and leave it a narrow column clamped at four lines ("…WavPack, which Ar"). The buttons now
/// move below and the message spans the toast. "Copied" keeps Close beside it, one line tall.
#[gpui::test]
fn a_long_error_gets_the_whole_width_and_a_short_notice_stays_on_one_line(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\tl", vec![file("wavpack.zip", 1)]);
    let (view, cx) = setup(cx, fs, Arc::new(FakeShell::default()), r"C:\tl");
    wait_until(cx, &view, "load", loaded(r"C:\tl"));
    view.update(cx, |v, cx| {
        v.notice.text = Some("Copied".to_owned());
        v.error = Some(
            "Couldn't extract wavpack.zip: Compressed with WavPack, which Iris can't read"
                .to_owned(),
        );
        v.error_action = Some(crate::explorer::ErrorAction::OpenDefault(PathBuf::from(
            r"C:\tl\wavpack.zip",
        )));
        cx.notify();
    });
    cx.run_until_parked();

    let notice = bounds(cx, "toast-notice-text");
    let notice_close = bounds(cx, "toast-notice-action-0");
    assert!(bounds(cx, "toast-error-action-1").bottom() < bounds(cx, "status-row").top());
    assert!(
        notice_close.left() >= notice.right() && notice_close.top() < notice.bottom(),
        "Close beside the notice: {notice:?} / {notice_close:?}"
    );
    assert!(
        notice.size.height < notice_close.size.height * 2.,
        "one line: {notice:?}"
    );

    let text = bounds(cx, "toast-error-text");
    let open = bounds(cx, "toast-error-action-0");
    let close = bounds(cx, "toast-error-action-1");
    assert!(
        open.top() >= text.bottom() && close.top() >= text.bottom(),
        "the buttons are below the message: {text:?} / {open:?} / {close:?}"
    );
    assert!(
        text.left() < open.left() && text.right() >= close.right() - px(1.),
        "the message spans the toast above them: {text:?} / {open:?} / {close:?}"
    );
    assert!(close.left() > open.right(), "Close last, at the right");
    assert!(
        text.size.height > notice.size.height * 1.5,
        "the message wraps rather than running off: {text:?}"
    );
}

#[gpui::test]
fn extension_progress_uses_the_same_corner_as_file_notices(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\tl", vec![file("archive.zip", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\tl");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\tl"));
    view.update(cx, |view, cx| {
        view.notice.text = Some("Copied".to_owned());
        cx.notify();
    });
    cx.run_until_parked();
    let standard = bounds(cx, "toast-notice-text");
    view.update(cx, |view, cx| {
        view.notice.text = None;
        cx.notify();
    });
    cx.update(|window, cx| {
        crate::extensions::download_notice::report_archive_progress_for_test(
            window.window_handle().window_id(),
            cx,
        );
    });
    cx.run_until_parked();
    let download = bounds(cx, "archive-tools-text");
    assert!((download.left() - standard.left()).abs() <= crate::theme::s_16());
    assert!(download.bottom() < bounds(cx, "status-row").top());
    assert!(
        download.size.height > standard.size.height,
        "the transfer text wraps"
    );
}

/// Another paste on the same drive stays queued behind the copy already doing work.
#[gpui::test]
fn a_second_paste_keeps_the_active_copy_in_the_toast(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let shell = Arc::new(FakeShell::default());
    let release = super::quiet_toasts::hold_operations(&shell);
    let (view, cx) = super::quiet_toasts::start_paste(cx, &shell);
    let first = view.update(cx, |v, _| {
        let (progress, _, _) = v.running.toast_progress().expect("the first paste");
        progress.work_total.store(100, Ordering::Relaxed);
        progress.work_done.store(25, Ordering::Relaxed);
        Arc::clone(progress)
    });
    cx.simulate_keystrokes("ctrl-v");
    wait_until(cx, &view, "second paste registered", |v| {
        v.running.count() == 2
    });
    let second = cx.update(|_, cx| {
        Arc::clone(
            &crate::op_center::OpCenter::jobs(cx)
                .last()
                .unwrap()
                .progress,
        )
    });
    wait_shell("second paste queued", || {
        second.queued.load(Ordering::Relaxed)
    });

    view.update(cx, |v, _| {
        let (progress, _, queue) = v.running.toast_progress().unwrap();
        assert!(Arc::ptr_eq(progress, &first));
        assert_eq!(queue, Some((1, 2)));
    });
    cx.executor()
        .advance_clock(crate::op_center::TOAST_DELAY + std::time::Duration::from_millis(50));
    cx.run_until_parked();
    assert!(cx.debug_bounds("toast-ops-text").is_some());
    assert!(cx.debug_bounds("search-index-footer").is_none());
    let status = cx.update(|_, cx| {
        let job = crate::op_center::OpCenter::jobs(cx).first().unwrap();
        job.transfer_detail(Some((1, 2))).unwrap()
    });
    assert!(
        status.contains("1/2") && status.contains("a.txt") && status.contains("25%"),
        "{status}"
    );
    release.send(()).unwrap();
    wait_shell("second paste started", || shell.ops().len() == 2);
    wait_until(cx, &view, "first paste finished", |v| {
        v.running.count() == 1
    });
    view.update(cx, |v, _| {
        let (progress, _, queue) = v.running.toast_progress().unwrap();
        assert!(Arc::ptr_eq(progress, &second));
        assert_eq!(queue, Some((2, 2)));
    });
    release.send(()).unwrap();
    wait_until(cx, &view, "both copies done", |v| v.running.count() == 0);
}
