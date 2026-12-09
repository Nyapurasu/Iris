//! GPUI tests for transitions (`motion.rs`): dismissed surfaces fade out as inert ghosts for
//! `motion::EXIT` and then go away, choices close at once, and cues play only right after the user
//! started them. Animations are off in tests, so each test turns them on for itself.

use std::time::Duration;

use super::*;
use crate::explorer::ViewMode;

/// Animations on for the test's lifetime.
struct Motion;

impl Motion {
    fn on() -> Self {
        crate::motion::force_for_test(true);
        Self
    }
}

impl Drop for Motion {
    fn drop(&mut self) {
        crate::motion::force_for_test(false);
    }
}

struct ResetMaterial;
impl Drop for ResetMaterial {
    fn drop(&mut self) {
        crate::theme::set_mica_available(false);
        crate::theme::set_acrylic(false);
    }
}

/// Past the exit fade (and the ghost's frame of slack).
fn after_exit(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(crate::motion::EXIT + Duration::from_millis(60));
    cx.run_until_parked();
}

fn menu_is_open(view: &Entity<Explorer>, cx: &mut VisualTestContext) -> bool {
    view.update(cx, |v, _| v.context_menu.open.is_some())
}

#[gpui::test]
fn quick_look_selection_glides_between_files(cx: &mut TestAppContext) {
    let _motion = Motion::on();
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\m", vec![file("a.txt", 1), file("b.txt", 2)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\m");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\m"));
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
    cx.simulate_keystrokes("down space");
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let first = cx.debug_bounds("ql-neighbor-0").unwrap();

    click_drawn(cx, "ql-neighbor-1");
    assert_eq!(view.update(cx, |v, _| v.quick_look.index), Some(1));
    assert_eq!(
        view.update(cx, |v, cx| v.preview.read(cx).neighbor_glide_from()),
        Some(first),
    );
}

#[gpui::test]
fn quick_look_keeps_its_title_above_a_rounded_acrylic_stage(cx: &mut TestAppContext) {
    let _motion = Motion::on();
    let _material = ResetMaterial;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\m", vec![file("a.txt", 1), file("b.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\m");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\m"));
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
    crate::theme::set_mica_available(true);
    let set_material = |cx: &mut VisualTestContext, material| {
        cx.update(|_, cx| {
            crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
                store.update(|settings| settings.material = material, cx);
            });
        });
        cx.run_until_parked();
    };
    set_material(cx, crate::settings::Material::Solid);
    cx.simulate_keystrokes("down space");
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(350));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let card = cx.debug_bounds("quick-look").unwrap();
    let title = cx.debug_bounds("ql-title-bar").unwrap();
    let stage = cx.debug_bounds("ql-stage").unwrap();
    let drawer = cx.debug_bounds("ql-neighbors").unwrap();
    assert!(stage.top() > title.bottom() && drawer.top() >= stage.top());
    assert!(stage.left() > card.left() && stage.right() < card.right());
    assert!(stage.bottom() < card.bottom());
    cx.simulate_mouse_move(stage.center(), None, gpui::Modifiers::none());
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("ql-title-bar"), Some(title));

    for acrylic in [false, true] {
        set_material(
            cx,
            if acrylic {
                crate::settings::Material::Acrylic
            } else {
                crate::settings::Material::Solid
            },
        );
        assert_eq!(cx.debug_bounds("ql-stage"), Some(stage));
        cx.update(|window, _| {
            let scale = window.scale_factor();
            let matches_card = |bounds: gpui::Bounds<gpui::ScaledPixels>| {
                (bounds.origin.x.0 - f32::from(card.origin.x) * scale).abs() <= 1.
                    && (bounds.origin.y.0 - f32::from(card.origin.y) * scale).abs() <= 1.
                    && (bounds.size.width.0 - f32::from(card.size.width) * scale).abs() <= 1.
                    && (bounds.size.height.0 - f32::from(card.size.height) * scale).abs() <= 1.
            };
            let quads = window.painted_quads();
            let shell = quads
                .iter()
                .find(|quad| matches_card(quad.bounds) && quad.corner_radii.top_left.0 > 0.)
                .expect("the card has a rounded fill");
            let corners = shell.corner_radii;
            assert_eq!(corners.top_left, corners.top_right);
            assert_eq!(corners.top_left, corners.bottom_left);
            assert_eq!(corners.top_left, corners.bottom_right);
            let opacity = shell.background.as_solid().unwrap().a;
            let backdrop = window
                .painted_backdrop_blurs()
                .iter()
                .find(|blur| matches_card(blur.bounds));
            if acrylic {
                assert!((0.8..1.).contains(&opacity));
                assert_eq!(backdrop.unwrap().corner_radii, corners);
            } else {
                assert_eq!(opacity, 1.);
                assert!(backdrop.is_none());
            }
        });
    }
    click_drawn(cx, "quick-look-close");
    assert!(!view.update(cx, |v, _| v.quick_look.open));
}

#[gpui::test]
fn settings_fades_out_after_returning_focus_and_can_reopen_during_its_exit(
    cx: &mut TestAppContext,
) {
    let _motion = Motion::on();
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\m", vec![file("a.txt", 1)]);
    let (ws, cx) = setup_workspace(cx, fs, r"C:\m");
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "load", loaded(r"C:\m"));
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-dialog").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-dialog").is_none());
    assert!(cx.debug_bounds("settings-dialog-closing").is_some());

    cx.simulate_keystrokes("down");
    assert_eq!(
        view.update(cx, |v, _| selected_name(v)),
        Some("a.txt".into())
    );
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    assert!(cx.debug_bounds("settings-dialog").is_some());
    assert!(cx.debug_bounds("settings-dialog-closing").is_none());

    close_settings(cx);
    assert!(cx.debug_bounds("settings-dialog-closing").is_some());
    after_exit(cx);
    assert!(cx.debug_bounds("settings-dialog-closing").is_none());
}

/// The Menu key opens the context menu like Shift+F10: it's the key most keyboard and screen
/// reader users press (#322).
#[gpui::test]
fn the_menu_key_opens_the_context_menu(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\m", vec![file("a.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\m");
    wait_until(cx, &view, "load", loaded(r"C:\m"));
    cx.simulate_keystrokes("home menu");
    assert!(menu_is_open(&view, cx));
}

#[gpui::test]
fn context_menu_windows_close_without_waiting_for_an_animation(cx: &mut TestAppContext) {
    let _motion = Motion::on();
    let _material = ResetMaterial;
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\m", vec![file("a.txt", 1), file("b.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\m");
    wait_until(cx, &view, "load", loaded(r"C:\m"));
    crate::theme::set_mica_available(true);

    let open_popup = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("home shift-f10");
        cx.run_until_parked();
        view.update(cx, |view, _| {
            view.context_menu
                .open
                .as_ref()
                .unwrap()
                .popup_for_test(0)
                .unwrap()
                .0
        })
    };
    for acrylic in [false, true] {
        crate::theme::set_acrylic(acrylic);
        let popup = open_popup(cx);
        cx.simulate_keystrokes("escape");
        assert!(!menu_is_open(&view, cx));
        assert!(cx.update(|_, cx| popup.update(cx, |_, _, _| ()).is_err()));
        cx.simulate_keystrokes("down");
        assert_eq!(
            view.update(cx, |v, _| selected_name(v)),
            Some("b.txt".into())
        );

        let reopened = open_popup(cx);
        after_exit(cx);
        assert!(cx.update(|_, cx| reopened.update(cx, |_, _, _| ()).is_ok()));
        run_command(&view, cx, MenuCommand::Open);
        assert!(!menu_is_open(&view, cx));
        assert!(cx.update(|_, cx| reopened.update(cx, |_, _, _| ()).is_err()));
    }
}

/// Closing Quick Look fades it out; the item stays loaded until the fade is over, then goes (the
/// preview pane is off). Opening it again during the fade drops the ghost.
#[gpui::test]
fn quick_look_fades_out_and_keeps_its_item_until_then(cx: &mut TestAppContext) {
    let _motion = Motion::on();
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\q", vec![file("a.txt", 1), file("b.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\q");
    wait_until(cx, &view, "load", loaded(r"C:\q"));
    assert!(!view.update(cx, |v, _| v.display.preview_pane));

    cx.simulate_keystrokes("home space");
    cx.run_until_parked();
    assert!(view.update(cx, |v, cx| v.quick_look.open
        && v.preview.read(cx).shown().is_some()));
    cx.simulate_keystrokes("escape");
    let (open, ghost, item) = view.update(cx, |v, cx| {
        (
            v.quick_look.open,
            v.quick_look.closing.is_some(),
            v.preview.read(cx).shown().is_some(),
        )
    });
    assert!(!open && ghost, "closed, fading out");
    assert!(item, "the ghost still has its item");
    after_exit(cx);
    let (ghost, item) = view.update(cx, |v, cx| {
        (
            v.quick_look.closing.is_some(),
            v.preview.read(cx).shown().is_some(),
        )
    });
    assert!(!ghost && !item, "both gone after the fade");

    cx.simulate_keystrokes("space escape space");
    let (open, ghost) = view.update(cx, |v, _| {
        (v.quick_look.open, v.quick_look.closing.is_some())
    });
    assert!(open && !ghost, "reopened: no ghost under it");
    after_exit(cx);
    assert!(
        view.update(cx, |v, cx| v.quick_look.open
            && v.preview.read(cx).shown().is_some()),
        "the late cleanup leaves an open Quick Look alone"
    );
}

/// A visible dropdown retains its rows through exit and can reverse before the deadline.
#[gpui::test]
fn view_options_flyout_reverses_until_exit_completes(cx: &mut TestAppContext) {
    let _motion = Motion::on();
    let fs = FakeFs::new();
    fs.insert_many(r"C:\v", 10);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\v");
    wait_until(cx, &view, "load", loaded(r"C:\v"));
    let toggle = |cx: &mut VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let bounds = cx
            .debug_bounds("view-options")
            .expect("the view options button is drawn");
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    };
    toggle(cx);
    after_exit(cx);
    assert!(cx.debug_bounds("vo-details").is_some());
    toggle(cx);
    assert!(
        cx.debug_bounds("vo-details").is_some(),
        "the outgoing rows are still painted"
    );
    cx.executor().advance_clock(Duration::from_millis(40));
    toggle(cx);
    after_exit(cx);
    assert!(
        cx.debug_bounds("vo-details").is_some(),
        "the new list survives the old deadline"
    );
    toggle(cx);
    after_exit(cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds("vo-details").is_none());
}

/// The operation center's list fades out when its button closes it, and reopening during the
/// fade shows the live list only.
#[gpui::test]
fn op_center_list_fades_out(cx: &mut TestAppContext) {
    let _motion = Motion::on();
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\o", vec![file("a.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\o");
    wait_until(cx, &view, "load", loaded(r"C:\o"));
    cx.update(|_, cx| {
        let (id, _) = crate::op_center::OpCenter::begin(cx, "copy", None);
        crate::op_center::OpCenter::finish::<String>(
            cx,
            id,
            "copy",
            &Ok(crate::shell::OpOutcome::Done),
        );
    });
    let toggle = |cx: &mut VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let bounds = cx
            .debug_bounds("op-center")
            .expect("the operation center button is drawn");
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    };
    let state = |cx: &mut VisualTestContext| {
        view.update(cx, |v, _| {
            (v.ops_list.is_open(), v.ops_list.closing.is_some())
        })
    };
    toggle(cx);
    assert_eq!(state(cx), (true, false));
    toggle(cx);
    assert_eq!(state(cx), (false, true), "closed at once, still fading out");
    toggle(cx);
    assert_eq!(state(cx), (true, false), "reopened: the ghost is dropped");
    toggle(cx);
    after_exit(cx);
    assert_eq!(state(cx), (false, false));
}

/// A notice that goes away fades out where it was, unless another notice takes its place.
#[gpui::test]
fn notices_fade_out_when_they_go_away(cx: &mut TestAppContext) {
    let _motion = Motion::on();
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\n", vec![file("a.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\n");
    wait_until(cx, &view, "load", loaded(r"C:\n"));
    let set = |cx: &mut VisualTestContext, notice: Option<&str>| {
        view.update(cx, |v, cx| {
            v.notice.text = notice.map(str::to_owned);
            cx.notify();
        });
        cx.run_until_parked();
    };
    let ghost =
        |cx: &mut VisualTestContext| view.update(cx, |v, _| v.notice.toast.closing_notice());
    set(cx, Some("Copied 3 items"));
    assert_eq!(ghost(cx), None);
    set(cx, None);
    assert_eq!(ghost(cx).as_deref(), Some("Copied 3 items"));
    set(cx, Some("Moved 1 item"));
    assert_eq!(ghost(cx), None, "a new notice replaces the ghost");
    set(cx, None);
    after_exit(cx);
    assert_eq!(ghost(cx), None, "gone after the fade");
}

/// Picking another layout plays the list's crossfade; a size change within Icons (direct
/// manipulation) and a folder's remembered view don't.
#[gpui::test]
fn only_a_chosen_layout_change_animates(cx: &mut TestAppContext) {
    let _motion = Motion::on();
    let fs = FakeFs::new();
    fs.insert_many(r"C:\l", 20);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\l");
    wait_until(cx, &view, "load", loaded(r"C:\l"));
    let serial = |cx: &mut VisualTestContext| view.update(cx, |v, _| v.view_cue.serial());
    let before = serial(cx);
    cx.simulate_keystrokes("ctrl-shift-2");
    assert_eq!(view.update(cx, |v, _| v.view_mode), ViewMode::Icons);
    let picked = serial(cx);
    assert_ne!(picked, before, "Details to Icons plays");
    cx.simulate_keystrokes("ctrl-shift-3");
    assert_eq!(serial(cx), picked, "another icon size doesn't");
    cx.simulate_keystrokes("ctrl-shift-6");
    assert_ne!(serial(cx), picked, "back to Details plays");
}

/// Cancelling a confirmation fades it out; confirming closes it at once and runs the operation.
#[gpui::test]
fn cancelled_confirmation_fades_out(cx: &mut TestAppContext) {
    let _motion = Motion::on();
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\c", vec![file("a.txt", 1), file("b.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\c");
    wait_until(cx, &view, "load", loaded(r"C:\c"));
    let state = |cx: &mut VisualTestContext| {
        view.update(cx, |v, _| {
            (
                v.confirm_title().is_some(),
                v.confirm_dialog.dialog.is_dismissing(),
            )
        })
    };
    cx.simulate_keystrokes("home shift-delete");
    assert_eq!(state(cx), (true, false));
    cx.simulate_keystrokes("escape");
    assert_eq!(state(cx), (false, true), "cancelled, fading out");
    cx.simulate_keystrokes("shift-delete");
    assert_eq!(
        state(cx),
        (true, false),
        "reopening discards the previous dismissal"
    );
    after_exit(cx);
    assert_eq!(
        state(cx),
        (true, false),
        "old timer leaves the new dialog open"
    );
    cx.simulate_keystrokes("escape");
    after_exit(cx);
    assert_eq!(state(cx), (false, false));
    cx.simulate_keystrokes("shift-delete enter");
    assert_eq!(state(cx), (false, false), "confirming leaves no ghost");
}

/// With Iris animations off (also the test default) nothing lingers:
/// dismissed surfaces vanish at once and no cue plays.
#[gpui::test]
fn reduced_motion_leaves_no_ghosts(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\r", vec![file("a.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\r");
    wait_until(cx, &view, "load", loaded(r"C:\r"));
    cx.simulate_keystrokes("home shift-f10 escape");
    assert!(!menu_is_open(&view, cx));
    cx.simulate_keystrokes("home shift-delete escape");
    assert!(view.update(cx, |v, _| !v.confirm_dialog.dialog.is_dismissing()));
    cx.simulate_keystrokes("space escape");
    assert!(view.update(cx, |v, _| v.quick_look.closing.is_none()));
    cx.simulate_keystrokes("ctrl-shift-2");
    assert!(!view.update(cx, |v, _| v.view_cue.live_at(std::time::Instant::now())));
}

/// #612: a refresh shows once its listing lands. With animations on the list fades back in from
/// blank, as File Explorer's flashes; opening another folder or the folder changing by itself
/// shows nothing.
#[gpui::test]
fn a_refresh_fades_the_list_in_when_it_lands(cx: &mut TestAppContext) {
    let _motion = Motion::on();
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\f", vec![dir("sub"), file("a.txt", 1)]);
    fs.insert_dir(r"C:\f\sub", vec![file("b.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\f");
    wait_until(cx, &view, "load", loaded(r"C:\f"));
    let flash = |cx: &mut VisualTestContext| view.update(cx, |v, _| v.refresh_flash_for_test());
    assert_eq!(flash(cx), (0, false), "opening a folder shows no refresh");

    cx.simulate_keystrokes("f5");
    wait_until(cx, &view, "the refresh lands", |v| {
        v.refresh_flash_for_test().0 == 1
    });
    assert!(
        !view.update(cx, |v, _| v.refresh_tinted()),
        "animations on: the list fades, the button isn't tinted"
    );

    view.update(cx, |v, cx| {
        v.navigate(PathBuf::from(r"C:\f\sub"), NavKind::New, cx);
    });
    wait_until(cx, &view, "sub", loaded(r"C:\f\sub"));
    assert_eq!(flash(cx).0, 1, "another folder opening is no refresh");
}

/// #612 with animations off: nothing moves; the refresh button's icon takes the accent color for
/// a moment instead, then goes back.
#[gpui::test]
fn a_refresh_without_animations_tints_the_button_for_a_moment(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\t", vec![file("a.txt", 1)]);
    let (view, cx) = setup(cx, fs, Arc::default(), r"C:\t");
    wait_until(cx, &view, "load", loaded(r"C:\t"));
    assert!(!view.update(cx, |v, _| v.refresh_tinted()));

    cx.simulate_keystrokes("f5");
    wait_until(cx, &view, "the refresh lands", |v| {
        v.refresh_flash_for_test().0 == 1
    });
    assert!(view.update(cx, |v, _| v.refresh_tinted()), "tinted");
    assert!(
        !view.update(cx, |v, _| v.refresh_flash_for_test().1),
        "no fade with animations off"
    );

    cx.executor()
        .advance_clock(crate::explorer::REFRESH_TINT + Duration::from_millis(10));
    cx.run_until_parked();
    assert!(!view.update(cx, |v, _| v.refresh_tinted()), "and back");
}

#[gpui::test]
fn batch_rename_template_drawer_can_reverse_midway(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let dir = r"C:\templates";
    fs.insert_dir(dir, vec![file("a.txt", 1), file("b.txt", 2)]);
    let (view, cx) = setup(cx, fs, Arc::default(), dir);
    wait_until(cx, &view, "load", loaded(dir));
    cx.simulate_resize(gpui::size(gpui::px(1360.), gpui::px(900.)));
    cx.simulate_keystrokes("home shift-end");
    right_click(&view, cx, Some(0));
    let _motion = Motion::on();
    run_command(&view, cx, MenuCommand::BatchRename);
    let panel_top = |cx: &mut VisualTestContext| {
        cx.update(gpui::Window::simulate_next_frame);
        cx.run_until_parked();
        cx.debug_bounds("batch-rename-dialog").unwrap().origin.y
    };
    let entering = panel_top(cx);
    cx.executor().advance_clock(Duration::from_millis(120));
    let halfway = panel_top(cx);
    cx.executor().advance_clock(Duration::from_millis(160));
    let resting = panel_top(cx);
    assert!(entering > halfway && halfway > resting);
    let preview_top = |cx: &mut VisualTestContext| {
        cx.update(gpui::Window::simulate_next_frame);
        cx.run_until_parked();
        cx.debug_bounds("br-preview-pane").unwrap().origin.y
            - cx.debug_bounds("br-presets").unwrap().origin.y
    };
    let closed = preview_top(cx);
    click_drawn(cx, "br-presets");
    cx.executor().advance_clock(Duration::from_millis(50));
    let opening = preview_top(cx);
    assert!(opening > closed);
    click_drawn(cx, "br-presets");
    let turning = preview_top(cx);
    assert!((turning - opening).abs() <= gpui::px(1.));
    cx.executor().advance_clock(Duration::from_millis(30));
    let closing = preview_top(cx);
    assert!(closing < opening && closing > closed);
    cx.executor().advance_clock(Duration::from_millis(240));
    assert_eq!(preview_top(cx), closed);
    click_drawn(cx, "br-presets");
    cx.executor().advance_clock(Duration::from_millis(260));
    let empty_drawer = preview_top(cx);
    cx.simulate_input("Test preset");
    click_drawn(cx, "br-save-preset");
    assert_eq!(preview_top(cx), empty_drawer);
    cx.executor().advance_clock(Duration::from_millis(45));
    let growing = preview_top(cx);
    cx.executor().advance_clock(Duration::from_millis(200));
    let populated = preview_top(cx);
    assert!(empty_drawer < growing && growing < populated);
    click_drawn(cx, "batch-rename-cancel");
    assert!(view.update(cx, |v, _| v.batch_rename.is_none()
        && v.batch_rename_closing.is_some()));
    cx.executor().advance_clock(Duration::from_millis(60));
    assert!(panel_top(cx) > resting);
    after_exit(cx);
    assert!(view.update(cx, |v, _| v.batch_rename_closing.is_none()));
}

#[gpui::test]
fn batch_rename_mode_indicator_and_pages_travel_together(cx: &mut TestAppContext) {
    let _motion = Motion::on();
    let fs = FakeFs::new();
    let dir = r"C:\rules";
    fs.insert_dir(dir, vec![file("a.txt", 1), file("b.txt", 2)]);
    let (view, cx) = setup(cx, fs, Arc::default(), dir);
    wait_until(cx, &view, "load", loaded(dir));
    cx.simulate_resize(gpui::size(gpui::px(1360.), gpui::px(900.)));
    cx.simulate_keystrokes("home shift-end");
    right_click(&view, cx, Some(0));
    run_command(&view, cx, MenuCommand::BatchRename);
    let advance = |cx: &mut VisualTestContext, ms| {
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.update(gpui::Window::simulate_next_frame);
        cx.run_until_parked();
    };
    advance(cx, 300);
    let x = |cx: &mut VisualTestContext, id| cx.debug_bounds(id).unwrap().center().x;
    let from = x(cx, "br-mode-replace");
    let to = x(cx, "br-mode-seq");
    let page = x(cx, "br-page-replace");
    assert!((x(cx, "br-mode-indicator") - from).abs() <= gpui::px(1.));
    click_drawn(cx, "br-mode-seq");
    advance(cx, 95);
    let mid = x(cx, "br-mode-indicator");
    assert!(from < mid && mid < to);
    assert!(x(cx, "br-page-replace") < page && x(cx, "br-page-seq") > page);
    click_drawn(cx, "br-mode-replace");
    assert!((x(cx, "br-mode-indicator") - mid).abs() <= gpui::px(1.));
    advance(cx, 300);
    assert_eq!(x(cx, "br-mode-indicator"), from);
    assert!(cx.debug_bounds("br-page-seq").is_none());
    click_drawn(cx, "br-mode-seq");
    cx.simulate_input("Archive");
    advance(cx, 300);
    assert_eq!(x(cx, "br-mode-indicator"), to);
    assert!(cx.debug_bounds("br-page-replace").is_none());
}
