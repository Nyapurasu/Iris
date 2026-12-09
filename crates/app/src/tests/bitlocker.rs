use super::*;

#[gpui::test]
#[expect(
    clippy::too_many_lines,
    reason = "exercises one interaction with shared fixtures"
)]
fn bitlocker_home_stays_visible_until_the_drive_unlocks(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let start = r"C:\start";
    let target = Path::new(r"E:\");
    fs.insert_dir(start, vec![]);
    fs.insert_dir(target, vec![file("secret.txt", 1)]);
    fs.fail_listing(target, Some(5));
    let shell = Arc::new(FakeShell::default());
    *shell.locked_bitlocker_path.lock() = Some(target.to_path_buf());
    let (grant, authorization) = flume::bounded(1);
    *shell.bitlocker_authorization.lock() = Some(authorization);
    let (answer, prompt) = flume::bounded(1);
    *shell.bitlocker_prompt.lock() = Some(prompt);
    let (ws, cx) = setup_workspace_with(cx, Arc::clone(&fs), Arc::clone(&shell), start);
    let view = ws.update(cx, |ws, _| ws.active_view().clone());
    wait_until(cx, &view, "start loaded", loaded(start));
    open_home(cx, false);
    shell.extra_places.lock().push(Place {
        label: "USB Drive (E:)".into(),
        path: target.to_path_buf(),
        kind: PlaceKind::Drive {
            remote: false,
            space: None,
            locked: true,
        },
    });
    cx.cx.update(crate::workspace::reload_places_everywhere);
    wait_until(cx, &view, "drive added", |v| {
        v.locked_drive_label(target).is_some()
    });
    assert!(cx.debug_bounds("home-card USB Drive (E:)").is_some());
    assert!(!view.update(cx, |v, _| v.bitlocker_open_for_test()));
    assert!(shell.bitlocker_authorizations.lock().is_empty());
    assert_eq!(settings(cx).bitlocker_in_iris, None);

    let tabs = ws.update(cx, |ws, _| ws.tab_views().count());
    click_drawn_with(
        cx,
        "home-card USB Drive (E:)",
        gpui::Modifiers::control_shift(),
    );
    wait_until(
        cx,
        &view,
        "first choice",
        super::super::explorer::Explorer::bitlocker_open_for_test,
    );
    assert_eq!(ws.update(cx, |ws, _| ws.tab_views().count()), tabs);
    assert!(cx.debug_bounds("home-card USB Drive (E:)").is_some());
    assert!(cx.debug_bounds("bitlocker-password").is_none());
    cx.simulate_keystrokes("escape");
    wait_until(cx, &view, "cancelled choice", |v| {
        !v.bitlocker_open_for_test()
    });
    assert!(cx.debug_bounds("home-card USB Drive (E:)").is_some());
    assert_eq!(settings(cx).bitlocker_in_iris, None);

    let position = cx
        .debug_bounds("home-card USB Drive (E:)")
        .unwrap()
        .center();
    cx.simulate_event(gpui::MouseDownEvent {
        button: gpui::MouseButton::Left,
        position,
        modifiers: gpui::Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(gpui::MouseUpEvent {
        button: gpui::MouseButton::Left,
        position,
        modifiers: gpui::Modifiers::none(),
        click_count: 2,
    });
    wait_until(cx, &view, "choice reopened", |v| {
        v.bitlocker_open_for_test()
    });
    click_drawn(cx, "bitlocker-authorize");
    wait_shell_in(cx, "administrator prompt", || {
        shell.bitlocker_authorizations.lock().len() == 1
    });
    assert!(cx.debug_bounds("bitlocker-password").is_none());
    assert!(view.update(cx, |v, _| v.error.is_none()));
    grant.send(true).unwrap();
    wait_until(cx, &view, "authorized", |v| !v.unlocking_drive_for_test());
    assert!(cx.debug_bounds("bitlocker-password").is_some());
    assert_eq!(settings(cx).bitlocker_in_iris, Some(true));
    assert!(
        cx.debug_bounds("bitlocker-explorer").unwrap().center().x
            < cx.debug_bounds("bitlocker-submit").unwrap().center().x
    );
    cx.simulate_capslock_change(true);
    cx.run_until_parked();
    let password = cx.debug_bounds("bitlocker-password-input").unwrap();
    let caps = cx.debug_bounds("bitlocker-caps-lock").unwrap();
    let reveal = cx.debug_bounds("bitlocker-reveal").unwrap();
    assert!(password.right() <= caps.left());
    assert!(caps.right() <= reveal.left());
    cx.simulate_capslock_change(false);
    cx.run_until_parked();
    assert!(cx.debug_bounds("bitlocker-caps-lock").is_none());
    cx.simulate_input("correct password");
    click_drawn(cx, "bitlocker-reveal");
    click_drawn(cx, "bitlocker-reveal");
    cx.simulate_keystrokes("enter");
    wait_shell_in(cx, "password received", || {
        shell.bitlocker_password_requests.lock().len() == 1
    });
    fs.fail_listing(target, None);
    *shell.locked_bitlocker_path.lock() = None;
    answer.send(true).unwrap();
    wait_until(cx, &view, "drive opened in place", loaded(r"E:\"));
    assert!(cx.debug_bounds("home-card USB Drive (E:)").is_none());
}

#[gpui::test]
fn bitlocker_settings_choose_off_explicitly_and_switch_with_arrows(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\start", vec![]);
    let (_, cx) = setup_workspace(cx, fs, r"C:\start");
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(1200.)));
    cx.dispatch_action(crate::workspace::OpenSettings);
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-f");
    cx.simulate_input(&t!("bitlocker.setting"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let on = cx.debug_bounds("bitlocker-in-iris-on").unwrap();
    let off = cx.debug_bounds("bitlocker-in-iris-off").unwrap();
    assert!(on.right() <= off.left());
    assert_eq!(settings(cx).bitlocker_in_iris, None);
    click_drawn(cx, "bitlocker-in-iris-off");
    assert_eq!(settings(cx).bitlocker_in_iris, Some(false));
    cx.simulate_keystrokes("left");
    cx.run_until_parked();
    assert_eq!(settings(cx).bitlocker_in_iris, Some(true));
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    assert_eq!(settings(cx).bitlocker_in_iris, Some(false));
}

#[gpui::test]
fn bitlocker_declined_uac_opens_file_explorer_and_remembers_the_choice(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let start = r"C:\start";
    let target = Path::new(r"D:\private");
    fs.insert_dir(start, vec![]);
    fs.fail_listing(target, Some(5));
    let shell = Arc::new(FakeShell::default());
    *shell.locked_bitlocker_path.lock() = Some(target.to_path_buf());
    let (grant, authorization) = flume::bounded(1);
    *shell.bitlocker_authorization.lock() = Some(authorization);
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), start);
    wait_until(cx, &view, "start loaded", loaded(start));
    let open = |cx: &mut VisualTestContext| {
        view.update(cx, |v, cx| {
            v.navigate(target.to_path_buf(), NavKind::New, cx);
        });
    };
    open(cx);
    wait_until(
        cx,
        &view,
        "first choice",
        super::super::explorer::Explorer::bitlocker_open_for_test,
    );
    click_drawn(cx, "bitlocker-authorize");
    wait_shell_in(cx, "administrator prompt", || {
        shell.bitlocker_authorizations.lock().len() == 1
    });
    grant.send(false).unwrap();
    wait_shell_in(cx, "native fallback", || {
        shell.bitlocker_requests.lock().len() == 1
    });
    wait_until(cx, &view, "native fallback finished", |v| {
        !v.bitlocker_open_for_test()
    });
    assert_eq!(settings(cx).bitlocker_in_iris, Some(false));
    assert!(shell.bitlocker_password_requests.lock().is_empty());
    open(cx);
    wait_shell_in(cx, "native fallback reused", || {
        shell.bitlocker_requests.lock().len() == 2
    });
    assert_eq!(shell.bitlocker_authorizations.lock().len(), 1);
    assert!(view.update(cx, |v, _| v.error.is_none() && loaded(start)(v)));
}

#[gpui::test]
fn bitlocker_passphrase_retries_without_opening_file_explorer(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let start = r"C:\start";
    let target = Path::new(r"D:\private");
    fs.insert_dir(start, vec![]);
    fs.insert_dir(target, vec![file("secret.txt", 1)]);
    // The drive may appear unavailable until the file system is unlocked.
    fs.fail_listing(target, Some(21));
    let shell = Arc::new(FakeShell::default());
    *shell.locked_bitlocker_path.lock() = Some(target.to_path_buf());
    let (grant, authorization) = flume::bounded(1);
    *shell.bitlocker_authorization.lock() = Some(authorization);
    let (answer, prompt) = flume::bounded(1);
    *shell.bitlocker_prompt.lock() = Some(prompt);
    let (view, cx) = setup(cx, Arc::clone(&fs), Arc::clone(&shell), start);
    wait_until(cx, &view, "start loaded", loaded(start));
    cx.update(|_, cx| {
        crate::settings::SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(|settings| settings.bitlocker_in_iris = Some(true), cx);
        });
    });
    view.update(cx, |v, cx| {
        v.navigate(target.to_path_buf(), NavKind::New, cx);
    });
    wait_shell_in(cx, "administrator prompt starts automatically", || {
        shell.bitlocker_authorizations.lock().len() == 1
    });
    assert!(cx.debug_bounds("bitlocker-authorize").is_none());
    assert!(cx.debug_bounds("bitlocker-password").is_none());
    grant.send(true).unwrap();
    wait_until(cx, &view, "Iris password dialog", |v| {
        !v.unlocking_drive_for_test()
    });

    cx.simulate_input("wrong password");
    cx.simulate_keystrokes("enter");
    wait_shell_in(cx, "password sent", || {
        shell.bitlocker_password_requests.lock().len() == 1
    });
    answer.send(false).unwrap();
    wait_until(cx, &view, "Iris allows a retry", |v| {
        v.bitlocker_open_for_test() && !v.unlocking_drive_for_test()
    });
    assert!(cx.debug_bounds("bitlocker-error").is_some());

    cx.simulate_input("right 密碼 ");
    cx.simulate_keystrokes("enter");
    wait_shell_in(cx, "second password sent", || {
        shell.bitlocker_password_requests.lock().len() == 2
    });
    assert_eq!(
        shell.bitlocker_password_requests.lock()[1],
        (target.to_path_buf(), "right 密碼 ".to_owned())
    );
    assert!(shell.bitlocker_requests.lock().is_empty());
    assert_eq!(shell.bitlocker_authorizations.lock().len(), 1);
    fs.fail_listing(target, None);
    answer.send(true).unwrap();
    wait_until(cx, &view, "unlocked folder", loaded(r"D:\private"));
    assert!(!view.update(cx, |v, _| v.bitlocker_open_for_test()));
}

#[gpui::test]
fn an_ordinary_access_denied_error_does_not_ask_to_unlock(cx: &mut TestAppContext) {
    let fs = FakeFs::new();
    let start = r"C:\start";
    let target = Path::new(r"D:\restricted");
    fs.insert_dir(start, vec![]);
    fs.fail_listing(target, Some(5));
    let shell = Arc::new(FakeShell::default());
    let (view, cx) = setup(cx, fs, Arc::clone(&shell), start);
    wait_until(cx, &view, "start loaded", loaded(start));
    view.update(cx, |v, cx| {
        v.navigate(target.to_path_buf(), NavKind::New, cx);
    });
    wait_shell_in(cx, "BitLocker status checked", || {
        !shell.bitlocker_checks.lock().is_empty()
    });
    wait_until(cx, &view, "ordinary error shown", |v| v.error.is_some());
    assert!(shell.bitlocker_requests.lock().is_empty());
    assert!(view.update(cx, |v, _| v.error_action.is_none()));
}
