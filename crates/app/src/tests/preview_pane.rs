//! GPUI tests: the preview pane and Quick Look.

use super::*;
use crate::explorer::{PreviewBody, PreviewData};
use crate::theme;

/// The preview pane shows the selection, not the keyboard cursor: once nothing is selected
/// (Esc here), it goes back to its empty state.
#[gpui::test]
fn preview_pane_empties_when_the_selection_is_cleared(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![file("a.txt", 5), file("b.txt", 5)]);
    fs.set_content(Path::new(r"C:\p\a.txt"), b"hello".to_vec());
    let (view, cx) = setup(cx, fs, Arc::new(FakeShell::default()), r"C:\p");
    wait_until(cx, &view, "load", loaded(r"C:\p"));
    view.update(cx, |v, cx| {
        v.display.preview_pane = true;
        cx.notify();
    });
    cx.simulate_keystrokes("down");
    wait_until_app(cx, &view, "a.txt previewed", |v, cx| {
        v.preview
            .read(cx)
            .shown()
            .is_some_and(|p| p.entry.name.as_ref() == "a.txt")
    });
    cx.simulate_keystrokes("escape");
    wait_until_app(cx, &view, "preview cleared", |v, cx| {
        v.selection.is_empty() && v.preview.read(cx).shown().is_none()
    });
    // The cursor is still on a.txt (arrow keys continue from there); selecting it again brings the
    // preview back.
    cx.simulate_keystrokes("ctrl-space");
    wait_until_app(cx, &view, "a.txt previewed again", |v, cx| {
        v.preview
            .read(cx)
            .shown()
            .is_some_and(|p| p.entry.name.as_ref() == "a.txt")
    });
}

/// Quick Look's buttons: next moves the cursor like ↓ and the card follows; an item without a
/// preview offers Open; Open on a folder enters it and closes Quick Look.
#[gpui::test]
fn quick_look_buttons_move_and_open(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\q",
        vec![dir("sub"), file("a.txt", 5), file("b.bin", 4)],
    );
    fs.insert_dir(r"C:\q\sub", vec![file("inner.txt", 1)]);
    fs.set_content(Path::new(r"C:\q\a.txt"), b"hello".to_vec());
    fs.set_content(Path::new(r"C:\q\b.bin"), vec![0, 1, 2, 3]);
    let (view, cx) = setup(
        cx,
        fs,
        Arc::new(FakeShell {
            no_thumbnails: true,
            ..FakeShell::default()
        }),
        r"C:\q",
    );
    wait_until(cx, &view, "load", loaded(r"C:\q"));
    cx.simulate_keystrokes("down space");
    let previewing = |name: &'static str| {
        move |v: &Explorer, cx: &App| {
            v.preview
                .read(cx)
                .shown()
                .is_some_and(|p| p.entry.name.as_ref() == name)
        }
    };
    wait_until_app(cx, &view, "folder preview", previewing("sub"));
    let click = |cx: &mut VisualTestContext, id: &'static str| {
        cx.run_until_parked();
        let bounds = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} should be drawn"));
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    };
    click(cx, "ql-next-item");
    wait_until_app(cx, &view, "next item", previewing("a.txt"));
    assert!(
        view.update(cx, |v, _| v.quick_look.open),
        "Quick Look stays open"
    );
    assert_eq!(
        view.update(cx, |v, _| selected_names(v)),
        ["sub"],
        "Quick Look steps its own list without mutating the file list selection"
    );
    // Nothing to show: a large icon and an Open button instead of a blank card.
    click(cx, "ql-next-item");
    wait_until_app(cx, &view, "binary file", |v, cx| {
        v.preview
            .read(cx)
            .shown()
            .is_some_and(|p| matches!(p.body, PreviewBody::Nothing))
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("ql-empty-open").is_some());
    cx.simulate_keystrokes("up up");
    wait_until_app(cx, &view, "back on the folder", previewing("sub"));
    click(cx, "ql-open");
    wait_until(cx, &view, "entered", loaded(r"C:\q\sub"));
    assert!(!view.update(cx, |v, _| v.quick_look.open));
}

/// Quick Look renders system type and per-file icons at the sizes of its own controls.
#[gpui::test]
fn quick_look_uses_windows_file_icons(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let plan = file("floor.dwg", 7);
    let program = file("program.exe", 7);
    let dir = Path::new(r"C:\quick-look-icons");
    fs.insert_dir(dir, vec![plan.clone(), program.clone()]);
    let (view, cx) = setup(
        cx,
        fs,
        Arc::new(FakeShell {
            no_thumbnails: true,
            ..FakeShell::default()
        }),
        dir.to_str().unwrap(),
    );
    wait_until(cx, &view, "load", loaded(dir.to_str().unwrap()));
    cx.simulate_keystrokes("down space");
    let scale = cx.update(|window, _| window.scale_factor());
    let type_icon = |size: gpui::Pixels| {
        crate::media::MediaKey::windows_entry(&plan, || dir.join(&*plan.name), size.into(), scale).0
    };
    let drawer = crate::media::MediaKey::windows_entry(
        &program,
        || dir.join(&*program.name),
        theme::icon_sm().into(),
        scale,
    )
    .1
    .unwrap();
    let title = type_icon(theme::icon_lg());
    let fallback = type_icon(theme::icon_hero());
    wait_until_app(cx, &view, "Windows icons for Quick Look", |view, cx| {
        let media = view.media.read(cx);
        [title.clone(), fallback.clone(), drawer.clone()]
            .iter()
            .all(|key| media.has_image(key))
    });
}

/// Ctrl+Shift+Enter in Quick Look is its Open with button: the app chooser for the file. On a
/// folder, or with Quick Look closed, it does nothing (#795).
#[gpui::test]
fn ctrl_shift_enter_opens_with_in_quick_look(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\q", vec![dir("sub"), file("a.txt", 5)]);
    fs.set_content(Path::new(r"C:\q\a.txt"), b"hello".to_vec());
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), r"C:\q");
    wait_until(cx, &view, "load", loaded(r"C:\q"));
    let previewing = |name: &'static str| {
        move |v: &Explorer, cx: &App| {
            v.preview
                .read(cx)
                .shown()
                .is_some_and(|p| p.entry.name.as_ref() == name)
        }
    };

    // Quick Look closed: the key is not for it.
    cx.simulate_keystrokes("down down ctrl-shift-enter");
    // On a folder, which has no Open with button.
    cx.simulate_keystrokes("up space");
    wait_until_app(cx, &view, "sub previewed", previewing("sub"));
    cx.simulate_keystrokes("ctrl-shift-enter");
    // On the file.
    cx.simulate_keystrokes("down");
    wait_until_app(cx, &view, "a.txt previewed", previewing("a.txt"));
    cx.simulate_keystrokes("ctrl-shift-enter");
    wait_shell("choose another app", || !shell.chose_app.lock().is_empty());
    cx.run_until_parked();
    assert_eq!(
        *shell.chose_app.lock(),
        [PathBuf::from(r"C:\q\a.txt")],
        "once, from the file in Quick Look"
    );
}

#[gpui::test]
fn long_markdown_reaches_past_the_old_head_in_quick_look(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let body = "An extended paragraph for a Markdown document. ".repeat(5) + "\n\n";
    let data = body.repeat(450) + "# End\n";
    fs.insert_dir(r"C:\docs", vec![file("long.md", data.len() as u64)]);
    fs.set_content(Path::new(r"C:\docs\long.md"), data.into_bytes());
    let (view, cx) = setup(cx, fs, Arc::new(FakeShell::default()), r"C:\docs");
    wait_until(cx, &view, "load", loaded(r"C:\docs"));
    cx.simulate_keystrokes("down space");
    wait_until_app(cx, &view, "last heading", |v, cx| {
        matches!(v.preview.read(cx).shown().map(|p|&p.body),
            Some(PreviewBody::Markdown(doc)) if doc.blocks.len()>400 && matches!(doc.blocks.last(), Some(iris_core::markdown::Block::Heading{text,..}) if text.text == "End"))
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
}

#[gpui::test]
fn space_opens_quick_look_with_text_preview(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\q",
        vec![file("a.txt", 11), file("b.bin", 4), file("c.md", 14)],
    );
    fs.set_content(Path::new(r"C:\q\a.txt"), b"hello\nworld".to_vec());
    fs.set_content(Path::new(r"C:\q\b.bin"), vec![0, 1, 2, 3]);
    fs.set_content(Path::new(r"C:\q\c.md"), b"# Title\n- item".to_vec());
    let (view, cx) = setup(
        cx,
        fs,
        Arc::new(FakeShell {
            no_thumbnails: true,
            ..FakeShell::default()
        }),
        r"C:\q",
    );
    wait_until(cx, &view, "load", loaded(r"C:\q"));
    cx.simulate_keystrokes("down space");
    assert!(view.update(cx, |v, _| v.quick_look.open));
    wait_until_app(cx, &view, "text preview", |v, cx| {
        matches!(
            v.preview.read(cx).shown().map(|p| &p.body),
            Some(body) if body.text().is_some_and(|t| t.contains("world"))
        )
    });
    // Down to the next item: a binary file has nothing to preview.
    cx.simulate_keystrokes("down");
    wait_until_app(cx, &view, "binary file", |v, cx| {
        v.preview.read(cx).shown().is_some_and(|p| {
            p.entry.name.as_ref() == "b.bin" && matches!(p.body, PreviewBody::Nothing)
        })
    });
    // Markdown gets its own layout.
    cx.simulate_keystrokes("down");
    wait_until_app(cx, &view, "Markdown preview", |v, cx| {
        matches!(
            v.preview.read(cx).shown().map(|p| &p.body),
            Some(PreviewBody::Markdown(doc)) if matches!(
                doc.blocks.first(),
                Some(iris_core::markdown::Block::Heading { level: 1, text }) if text.text == "Title"
            )
        )
    });
    cx.simulate_keystrokes("up");
    // Esc closes Quick Look first; the file list's original selection was never moved.
    cx.simulate_keystrokes("escape");
    assert!(!view.update(cx, |v, _| v.quick_look.open));
    assert_eq!(view.update(cx, |v, _| selected_names(v)), ["a.txt"]);
    // During type-to-select, space is part of the name.
    cx.simulate_keystrokes("a space");
    assert!(!view.update(cx, |v, _| v.quick_look.open));
}

/// Quick Look owns the wheel while open (the list underneath doesn't scroll), and once it's
/// closed, however that happens, a plain click only selects; it never pops up again.
#[gpui::test]
fn quick_look_owns_the_wheel_and_closes_for_good(cx: &mut TestAppContext) {
    use gpui::{Modifiers, ScrollDelta, ScrollEvent, point, px};
    let fs = FakeFs::new();
    fs.insert_many(r"C:\q", 200);
    fs.insert_many(r"C:\other", 3);
    let (view, cx) = setup(cx, fs, Arc::new(FakeShell::default()), r"C:\q");
    wait_until(cx, &view, "load", loaded(r"C:\q"));
    let list = view.update(cx, |v, _| v.list_bounds_for_test());
    let over_list = list.origin + point(px(80.), px(100.));
    let wheel = |cx: &mut VisualTestContext| {
        cx.simulate_event(ScrollEvent {
            position: over_list,
            delta: ScrollDelta::Lines(point(0., -5.)),
            ..ScrollEvent::default()
        });
    };
    let scrolled = |cx: &mut VisualTestContext| view.update(cx, |v, _| v.list_scroll_for_test().y);

    // The wheel scrolls the list normally...
    cx.simulate_keystrokes("down");
    wheel(cx);
    assert!(
        scrolled(cx) < px(0.),
        "the wheel should scroll the plain list"
    );
    // ...but not while Quick Look is open.
    cx.simulate_keystrokes("space");
    assert!(view.update(cx, |v, _| v.quick_look.open));
    cx.run_until_parked();
    let before = scrolled(cx);
    wheel(cx);
    assert_eq!(scrolled(cx), before, "list scrolled behind Quick Look");

    // Esc closes it; a plain click afterwards only selects.
    cx.simulate_keystrokes("escape");
    assert!(!view.update(cx, |v, _| v.quick_look.open));
    let row_h = view.update(cx, |v, _| v.row_height());
    let row = |n: f32| list.origin + point(px(80.), row_h * n);
    cx.simulate_click(row(2.5), Modifiers::default());
    assert!(
        !view.update(cx, |v, _| v.quick_look.open),
        "click reopened Quick Look"
    );

    // Leaving the folder closes it too, rather than hiding it until the next click.
    cx.simulate_keystrokes("space");
    assert!(view.update(cx, |v, _| v.quick_look.open));
    view.update(cx, |v, cx| {
        v.navigate(PathBuf::from(r"C:\other"), NavKind::New, cx);
    });
    wait_until(cx, &view, "other folder", loaded(r"C:\other"));
    assert!(!view.update(cx, |v, _| v.quick_look.open));
    cx.simulate_click(row(0.5), Modifiers::default());
    cx.run_until_parked();
    assert!(
        !view.update(cx, |v, _| v.quick_look.open),
        "click reopened Quick Look"
    );

    // So does switching to another window.
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.simulate_keystrokes("space");
    assert!(view.update(cx, |v, _| v.quick_look.open));
    cx.deactivate_window();
    assert!(!view.update(cx, |v, _| v.quick_look.open));
}

/// A read of the preview lands in the preview alone: it redraws, and the pane around it (its
/// list, toolbar and status row) isn't asked to.
#[gpui::test]
fn a_landing_preview_redraws_only_the_preview(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\p", vec![file("a.txt", 5), file("b.txt", 5)]);
    fs.set_content(Path::new(r"C:\p\a.txt"), b"hello".to_vec());
    let (view, cx) = setup(cx, fs, Arc::new(FakeShell::default()), r"C:\p");
    wait_until(cx, &view, "load", loaded(r"C:\p"));
    view.update(cx, |v, cx| {
        v.display.preview_pane = true;
        cx.notify();
    });
    cx.simulate_keystrokes("down");
    wait_until_app(cx, &view, "a.txt read", |v, cx| {
        v.preview.read(cx).shown().is_some_and(|p| {
            p.entry.name.as_ref() == "a.txt" && matches!(p.body, PreviewBody::Text { .. })
        })
    });
    cx.run_until_parked();

    let preview = view.read_with(cx, |v, _| v.preview.clone());
    let pane_notified = std::rc::Rc::new(std::cell::Cell::new(0_usize));
    let preview_notified = std::rc::Rc::new(std::cell::Cell::new(0_usize));
    let _pane = {
        let count = std::rc::Rc::clone(&pane_notified);
        cx.update(|_, cx| cx.observe(&view, move |_, _| count.set(count.get() + 1)))
    };
    let _preview = {
        let count = std::rc::Rc::clone(&preview_notified);
        cx.update(|_, cx| cx.observe(&preview, move |_, _| count.set(count.get() + 1)))
    };

    view.update(cx, |v, cx| {
        v.preview_landed_for_test(PreviewData::Unreadable("gone".into()), cx);
    });
    cx.run_until_parked();

    assert!(
        preview.read_with(cx, |p, _| p
            .shown()
            .is_some_and(|p| matches!(p.body, PreviewBody::Unreadable(_)))),
        "the read landed"
    );
    assert!(preview_notified.get() >= 1, "the preview redrew");
    assert_eq!(pane_notified.get(), 0, "the pane was asked to redraw");
}

/// In Quick Look, only Up/Down switch files in Quick Look's own list (even in Icons grid view),
/// leaving the underlying file list's selection untouched; Left/Right/PageDown/Home/End/letters
/// do not switch files.
#[gpui::test]
fn quick_look_only_switches_own_list_with_up_and_down(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(
        r"C:\ql",
        vec![
            file("a.txt", 3),
            file("b.txt", 3),
            file("c.txt", 3),
            file("d.txt", 3),
            file("e.txt", 3),
        ],
    );
    for name in ["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"] {
        fs.set_content(
            Path::new(&format!(r"C:\ql\{name}")),
            name.as_bytes().to_vec(),
        );
    }
    let (view, cx) = setup(cx, fs, Arc::new(FakeShell::default()), r"C:\ql");
    wait_until(cx, &view, "load", loaded(r"C:\ql"));
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
    view.update(cx, |v, cx| {
        v.pick_view_mode(crate::explorer::ViewMode::Icons, cx);
    });
    cx.run_until_parked();

    let previewing = |name: &'static str| {
        move |v: &Explorer, cx: &App| {
            v.preview
                .read(cx)
                .shown()
                .is_some_and(|p| p.entry.name.as_ref() == name)
        }
    };
    cx.simulate_keystrokes("down space");
    wait_until_app(cx, &view, "a.txt previewed", previewing("a.txt"));
    assert_eq!(view.update(cx, |v, _| selected_names(v)), ["a.txt"]);

    // Left/Right/PageDown/End/Home/typeahead must NOT switch files or mutate file list selection.
    cx.simulate_keystrokes("right left pagedown end home e");
    cx.run_until_parked();
    assert!(view.update(cx, |v, cx| previewing("a.txt")(v, cx)));
    assert_eq!(view.update(cx, |v, _| selected_names(v)), ["a.txt"]);

    // Down steps by +1 in Quick Look's list (not by grid columns), leaving file list on a.txt.
    cx.simulate_keystrokes("down");
    wait_until_app(cx, &view, "b.txt previewed", previewing("b.txt"));
    assert_eq!(view.update(cx, |v, _| v.quick_look.index), Some(1));
    assert_eq!(view.update(cx, |v, _| selected_names(v)), ["a.txt"]);
    assert_eq!(view.update(cx, |v, _| v.cursor), Some(0));

    // Up steps back by -1 to a.txt.
    cx.simulate_keystrokes("up");
    wait_until_app(cx, &view, "a.txt again", previewing("a.txt"));
    assert_eq!(view.update(cx, |v, _| selected_names(v)), ["a.txt"]);
}

/// Turning the side preview pane on and off animates smoothly when motion is enabled.
#[gpui::test]
fn preview_pane_animates_open_and_close(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\pm", vec![file("a.txt", 5)]);
    fs.set_content(Path::new(r"C:\pm\a.txt"), b"hello".to_vec());
    let (view, cx) = setup(cx, fs, Arc::new(FakeShell::default()), r"C:\pm");
    wait_until(cx, &view, "load", loaded(r"C:\pm"));
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
    cx.run_until_parked();
    crate::motion::force_for_test(true);

    // Turn preview pane ON: midway through 180ms animation, factor is strictly between 0 and 1.
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .update(cx, |s, cx| s.update(|st| st.preview_pane = true, cx));
    });
    cx.executor().advance_clock(Duration::from_millis(60));
    cx.update(|window, _| window.refresh());
    let mid_open = view.update(cx, |v, cx| {
        v.preview_motion
            .factor_at(cx.background_executor().now(), v.display.preview_pane)
    });
    assert!(
        mid_open > 0. && mid_open < 1.,
        "opening should be mid-transition, got {mid_open}"
    );

    // Finish opening.
    cx.executor().advance_clock(Duration::from_millis(200));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds("preview-pane").is_some());

    // Turn preview pane OFF: stays mounted while collapsing smoothly, then unmounts.
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx)
            .update(cx, |s, cx| s.update(|st| st.preview_pane = false, cx));
    });
    cx.executor().advance_clock(Duration::from_millis(60));
    cx.update(|window, _| window.refresh());
    let mid_close = view.update(cx, |v, cx| {
        v.preview_motion
            .factor_at(cx.background_executor().now(), v.display.preview_pane)
    });
    assert!(
        mid_close > 0. && mid_close < 1.,
        "closing should be mid-transition, got {mid_close}"
    );
    assert!(
        cx.debug_bounds("preview-pane").is_some(),
        "preview pane remains visible while collapsing"
    );

    cx.executor().advance_clock(Duration::from_millis(200));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("preview-pane").is_none(),
        "preview pane unmounts after close transition completes"
    );
    crate::motion::force_for_test(false);
}
