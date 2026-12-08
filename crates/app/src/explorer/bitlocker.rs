//! The drive password dialog and continuation of the navigation that encountered the lock.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    App, ClickEvent, Context, Entity, FocusHandle, Focusable as _, Subscription, Task, Window,
    anchored, deferred, div, point, prelude::*, px,
};
use iris_core::NavKind;
use rust_i18n::t;

use super::{BitLockerRequest, ErrorAction, Explorer, spawn_thread};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::components::{
    Button, Dialog, DialogButtons, DialogSlot, DialogWidth, IconButton, IconButtonSize, error_line,
    field_frame,
};
use crate::net_dialog::label;
use crate::settings::SettingsStore;
use crate::shell::{PlaceKind, ShellError, WindowRef};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

type Resume = Box<dyn FnOnce(&mut Window, &mut App)>;
type Submission = (Password, flume::Sender<Result<bool, ShellError>>);

#[derive(Default)]
pub(super) struct BitLockerPrompt {
    pending: Option<BitLockerRequest>,
    dialog: DialogSlot<UnlockForm>,
    attempt: Option<Task<()>>,
    restore_focus: Option<FocusHandle>,
    resume: Option<Resume>,
    resumed: bool,
    checking: Option<Task<()>>,
}

struct UnlockForm {
    request: BitLockerRequest,
    password: Entity<TextInput>,
    focus: FocusHandle,
    feedback: Option<String>,
    _input: Subscription,
    _activation: Subscription,
    previous_focus: Option<FocusHandle>,
    owner: Option<WindowRef>,
    offer_choice: bool,
    session: Option<flume::Sender<Submission>>,
    focus_password: bool,
    native: bool,
    #[cfg(windows)]
    input_mode: Option<crate::platform::windows::popup_input::EnglishMode>,
}

/// Clears the worker's copy of the password when the request finishes.
struct Password(String);

impl Drop for Password {
    fn drop(&mut self) {
        // SAFETY: zero bytes preserve UTF-8, and this temporary copy is owned by the worker.
        for byte in unsafe { self.0.as_bytes_mut() } {
            // SAFETY: each byte is still live and uniquely borrowed.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
    }
}

impl Explorer {
    pub(crate) fn locked_drive_label(&self, path: &Path) -> Option<&str> {
        if !path.is_absolute() {
            return None;
        }
        let root = path.ancestors().last()?;
        let letter = crate::place_names::drive_letter(root)?;
        self.places
            .iter()
            .find(|place| {
                matches!(place.kind, PlaceKind::Drive { locked: true, .. })
                    && crate::place_names::drive_letter(&place.path) == Some(letter)
            })
            .map(|place| place.label.as_str())
    }

    /// Keep the current page and tab until the requested drive is accessible.
    pub(crate) fn intercept_bitlocker(
        &mut self,
        path: PathBuf,
        resume: Resume,
        cx: &mut Context<Self>,
    ) {
        if self.bitlocker.checking.is_some()
            || self.bitlocker.pending.is_some()
            || self.bitlocker.dialog.is_open()
            || self.bitlocker.resumed
        {
            return;
        }
        let request = BitLockerRequest {
            path,
            kind: NavKind::New,
            select: Vec::new(),
        };
        let shell = Arc::clone(&self.services.shell);
        let (tx, rx) = flume::bounded(1);
        let path = request.path.clone();
        let fs = Arc::clone(&self.services.fs);
        spawn_thread("bitlocker-status", move || {
            let locked = shell.bitlocker_locked(&path);
            let still_available = locked
                || path
                    .ancestors()
                    .last()
                    .is_some_and(|root| fs.stat(root).is_ok());
            let _ = tx.send((locked, still_available));
        });
        self.bitlocker.checking = Some(cx.spawn(async move |this, cx| {
            let locked = rx.recv_async().await;
            let _ = this.update(cx, |this, cx| {
                this.bitlocker.checking = None;
                if let Ok((locked, true)) = locked {
                    this.bitlocker.resume = Some(resume);
                    if locked {
                        this.ask_bitlocker(request, cx);
                    } else {
                        this.reload_places();
                        this.bitlocker.resumed = true;
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn show_locked_drive(&mut self, request: BitLockerRequest, cx: &mut Context<Self>) {
        if let Some(failed) = self.failed.as_mut() {
            failed.reason = t!("bitlocker.locked").into_owned();
            self.error_action = Some(ErrorAction::UnlockDrive(request.clone()));
        }
        if request.kind != NavKind::Refresh {
            self.ask_bitlocker(request, cx);
        }
    }

    pub(super) fn ask_bitlocker(&mut self, request: BitLockerRequest, cx: &mut Context<Self>) {
        if !self.bitlocker.dialog.is_open() && self.bitlocker.pending.is_none() {
            self.bitlocker.pending = Some(request);
            cx.notify();
        }
    }

    pub(crate) fn prepare_bitlocker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.bitlocker.restore_focus.take() {
            window.focus(&focus, cx);
        }
        if std::mem::take(&mut self.bitlocker.resumed)
            && let Some(resume) = self.bitlocker.resume.take()
        {
            window.defer(cx, resume);
        }
        if let Some(form) = self.bitlocker.dialog.as_mut()
            && std::mem::take(&mut form.focus_password)
        {
            window.focus(&form.password.focus_handle(cx), cx);
            #[cfg(windows)]
            self.schedule_bitlocker_english(window, cx);
        }
        let Some(request) = self.bitlocker.pending.take() else {
            return;
        };
        let password = cx.new(|cx| {
            let mut input = TextInput::new("", cx);
            input.set_masked(true, cx);
            input
        });
        let input = cx.subscribe_in(
            &password,
            window,
            |this, _, event, window, cx| match event {
                InputEvent::Confirm => this.submit_bitlocker(cx),
                InputEvent::Cancel => this.cancel_bitlocker(window, cx),
                InputEvent::Changed => cx.notify(),
            },
        );
        let focus = cx.focus_handle();
        let previous_focus = window.focused(cx);
        window.focus(&focus, cx);
        let preference = bitlocker_preference(cx);
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                #[cfg(windows)]
                this.schedule_bitlocker_english(window, cx);
            } else if let Some(form) = this.bitlocker.dialog.as_mut() {
                form.end_password_input();
                if form.password.read(cx).password_revealed() {
                    form.password
                        .update(cx, |input, cx| input.reveal_password(false, cx));
                }
            }
        });
        self.bitlocker.dialog.show(UnlockForm {
            request,
            password,
            focus,
            feedback: None,
            _input: input,
            _activation: activation,
            previous_focus,
            owner: Self::owner_from(window),
            offer_choice: preference.is_none(),
            session: None,
            focus_password: false,
            native: false,
            #[cfg(windows)]
            input_mode: None,
        });
        match preference {
            Some(true) => self.authorize_bitlocker(cx),
            Some(false) => self.open_bitlocker_in_explorer(false, cx),
            None => {}
        }
    }

    #[cfg(windows)]
    fn schedule_bitlocker_english(&self, window: &mut Window, cx: &Context<Self>) {
        let Some(form) = self
            .bitlocker
            .dialog
            .as_ref()
            .filter(|form| form.session.is_some())
        else {
            return;
        };
        let password = form.password.downgrade();
        let view = cx.weak_entity();
        // The text handler associates the window's IME context when the password field paints.
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(form) = this.bitlocker.dialog.as_mut()
                        && password.upgrade().as_ref() == Some(&form.password)
                        && form.session.is_some()
                        && form.input_mode.is_none()
                        && window.is_window_active()
                        && form.password.focus_handle(cx).is_focused(window)
                    {
                        form.input_mode = Self::owner_from(window).and_then(|owner| {
                            crate::platform::windows::popup_input::EnglishMode::enter(owner, None)
                        });
                    }
                });
            });
        });
    }

    pub(super) fn bitlocker_drive_removed(
        &mut self,
        places: &[crate::shell::Place],
        cx: &mut Context<Self>,
    ) {
        let form = self.bitlocker.dialog.as_ref();
        let path = form
            .map(|form| &form.request.path)
            .or_else(|| self.bitlocker.pending.as_ref().map(|request| &request.path));
        let removed = path
            .and_then(|path| path.ancestors().last())
            .is_some_and(|root| {
                self.locked_drive_label(root).is_some()
                    && !places.iter().any(|place| {
                        crate::place_names::drive_letter(&place.path)
                            == crate::place_names::drive_letter(root)
                    })
            });
        if removed {
            let focus = form.and_then(|form| form.previous_focus.clone());
            self.clear_bitlocker(cx);
            self.bitlocker.restore_focus = focus;
        }
    }

    pub(super) fn clear_bitlocker(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = self.bitlocker.dialog.as_ref() {
            form.password.update(cx, |input, cx| input.set_text("", cx));
        }
        self.bitlocker = BitLockerPrompt::default();
    }

    fn cancel_bitlocker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self
            .bitlocker
            .dialog
            .as_mut()
            .and_then(|form| {
                form.end_password_input();
                form.password.update(cx, |input, cx| input.set_text("", cx));
                // The departing frame keeps its password layout until the fade finishes.
                form.previous_focus.take()
            })
            .unwrap_or_else(|| self.list_focus.clone());
        self.bitlocker.attempt = None;
        self.bitlocker.resume = None;
        DialogSlot::dismiss(
            self,
            |this| &mut this.bitlocker.dialog,
            Some((&focus, window)),
            cx,
        );
    }

    fn authorize_bitlocker(&mut self, cx: &mut Context<Self>) {
        if self.bitlocker.attempt.is_some() {
            return;
        }
        let Some(form) = self.bitlocker.dialog.as_mut() else {
            return;
        };
        form.offer_choice = false;
        form.feedback = None;
        let path = form.request.path.clone();
        let shell = Arc::clone(&self.services.shell);
        let (ready, status) = flume::bounded(1);
        let (submit, passwords) = flume::bounded::<Submission>(1);
        spawn_thread("bitlocker-authorize", move || {
            match shell.bitlocker_authorize(&path) {
                Ok(Some(mut unlock)) => {
                    if ready.send(Ok(true)).is_ok() {
                        while let Ok((secret, result)) = passwords.recv() {
                            let outcome = unlock(&secret.0);
                            let finished = !matches!(outcome, Ok(false));
                            if result.send(outcome).is_err() || finished {
                                break;
                            }
                        }
                    }
                }
                Ok(None) => {
                    let _ = ready.send(Ok(false));
                }
                Err(error) => {
                    let _ = ready.send(Err(error));
                }
            }
        });
        self.bitlocker.attempt = Some(cx.spawn(async move |this, cx| {
            let status = status.recv_async().await;
            let _ = this.update(cx, |this, cx| {
                this.bitlocker.attempt = None;
                let Some(form) = this.bitlocker.dialog.as_mut() else {
                    return;
                };
                match status {
                    Ok(Ok(true)) => {
                        if bitlocker_preference(cx).is_none() {
                            set_bitlocker_preference(true, cx);
                        }
                        form.session = Some(submit);
                        form.focus_password = true;
                    }
                    Ok(Ok(false)) => this.open_bitlocker_in_explorer(true, cx),
                    Ok(Err(error)) => {
                        form.feedback = Some(
                            t!("bitlocker.authorization_failed", error = error.to_string())
                                .into_owned(),
                        );
                    }
                    Err(_) => {
                        form.feedback =
                            Some(t!("bitlocker.authorization_failed", error = "—").into_owned());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn submit_bitlocker(&mut self, cx: &mut Context<Self>) {
        if self.bitlocker.attempt.is_some() {
            return;
        }
        let Some(form) = self.bitlocker.dialog.as_mut() else {
            return;
        };
        let Some(session) = &form.session else { return };
        if form.password.read(cx).text().is_empty() {
            return;
        }
        let password = Password(form.password.read(cx).text().to_owned());
        form.password.update(cx, |input, cx| {
            input.reveal_password(false, cx);
            input.set_text("", cx);
        });
        form.feedback = None;
        let (tx, rx) = flume::bounded(1);
        if session.try_send((password, tx)).is_err() {
            form.session = None;
            form.end_password_input();
            form.feedback = Some(t!("bitlocker.authorization_expired").into_owned());
            cx.notify();
            return;
        }
        self.wait_for_unlock(rx, false, cx);
    }

    fn open_bitlocker_in_explorer(&mut self, remember_if_unset: bool, cx: &mut Context<Self>) {
        if self.bitlocker.attempt.is_some() {
            return;
        }
        let Some(form) = self.bitlocker.dialog.as_mut() else {
            return;
        };
        form.session = None;
        form.offer_choice = false;
        form.end_password_input();
        form.password.update(cx, |input, cx| input.set_text("", cx));
        form.feedback = None;
        form.native = true;
        if remember_if_unset && bitlocker_preference(cx).is_none() {
            set_bitlocker_preference(false, cx);
        }
        let shell = Arc::clone(&self.services.shell);
        let path = form.request.path.clone();
        let owner = form.owner;
        let (tx, rx) = flume::bounded(1);
        spawn_thread("bitlocker-explorer", move || {
            let _ = tx.send(shell.bitlocker_unlock(&path, owner));
        });
        self.wait_for_unlock(rx, true, cx);
    }

    fn wait_for_unlock(
        &mut self,
        rx: flume::Receiver<Result<bool, ShellError>>,
        native: bool,
        cx: &mut Context<Self>,
    ) {
        self.bitlocker.attempt = Some(cx.spawn(async move |this, cx| {
            let result = rx.recv_async().await;
            let _ = this.update(cx, |this, cx| {
                this.bitlocker.attempt = None;
                let Some(form) = this.bitlocker.dialog.as_mut() else {
                    return;
                };
                form.native = false;
                match result {
                    Ok(Ok(true)) => {
                        let request = form.request.clone();
                        let focus = form.previous_focus.clone();
                        this.bitlocker.dialog.take();
                        this.error = None;
                        this.error_action = None;
                        if this.bitlocker.resume.is_some() {
                            this.bitlocker.resumed = true;
                        } else {
                            this.navigate_selecting_all(
                                request.path,
                                request.kind,
                                request.select,
                                cx,
                            );
                        }
                        this.bitlocker.restore_focus = focus;
                        this.reload_places();
                    }
                    Ok(Ok(false)) if native => {
                        this.bitlocker.restore_focus = form.previous_focus.clone();
                        this.bitlocker.dialog.take();
                        this.bitlocker.resume = None;
                        this.reload_places();
                    }
                    Ok(Ok(false)) => {
                        form.feedback = Some(t!("bitlocker.wrong_password").into_owned());
                        form.focus_password = true;
                    }
                    result => {
                        form.session = None;
                        form.end_password_input();
                        let error = match result {
                            Ok(Err(error)) => error.to_string(),
                            _ => "—".to_owned(),
                        };
                        let key = if native {
                            "bitlocker.launch_failed"
                        } else {
                            "bitlocker.unlock_failed"
                        };
                        form.feedback = Some(t!(key, error = error).into_owned());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn render_bitlocker(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let busy = self.bitlocker.attempt.is_some();
        let dialog = self.bitlocker.dialog.render(|form, leaving| {
            let has_password = form.session.is_some();
            // Windows owns the prompt while authorizing Iris or unlocking in File Explorer.
            if form.native || (busy && !has_password) {
                return None;
            }
            let explorer = Button::new(
                "bitlocker-explorer",
                t!("bitlocker.use_explorer").into_owned(),
            )
            .key_stop()
            .disabled(busy)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.open_bitlocker_in_explorer(true, cx);
            }));
            let submit = if has_password {
                Button::new("bitlocker-submit", t!("bitlocker.unlock").into_owned())
                    .disabled(busy || form.password.read(cx).text().is_empty())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.submit_bitlocker(cx)))
            } else {
                Button::new("bitlocker-authorize", t!("bitlocker.use_iris").into_owned())
                    .uac_shield()
                    .disabled(busy)
                    .on_click(
                        cx.listener(|this, _: &ClickEvent, _, cx| this.authorize_bitlocker(cx)),
                    )
            };
            let actions = DialogButtons::new(
                Button::new("bitlocker-cancel", t!("confirm.cancel").into_owned()).on_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.cancel_bitlocker(window, cx)
                    }),
                ),
                submit,
            )
            .child(explorer);
            let device = self
                .locked_drive_label(&form.request.path)
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    crate::place_names::drive_letter(&form.request.path).map_or_else(
                        || form.request.path.display().to_string(),
                        |letter| format!("{letter}:"),
                    )
                });
            let title = if form.offer_choice {
                t!("bitlocker.choose_title", device = &device)
            } else {
                t!("bitlocker.locked")
            };
            Some(
                Dialog::new("bitlocker-dialog", title.into_owned())
                    .message(if form.offer_choice {
                        t!("bitlocker.choose_desc").into_owned()
                    } else {
                        device
                    })
                    .width(DialogWidth::Form)
                    .viewport(window.viewport_size())
                    .focus_scope(&form.focus)
                    .on_cancel({
                        let view = cx.weak_entity();
                        move |window, cx: &mut App| {
                            let _ = view.update(cx, |this, cx| this.cancel_bitlocker(window, cx));
                        }
                    })
                    .when(has_password, |dialog| {
                        dialog.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(theme::s_4())
                                .child(label(t!("net.password").into_owned()))
                                .child(Self::bitlocker_password_field(
                                    form, leaving, busy, window, cx,
                                )),
                        )
                    })
                    .when(busy, |dialog| {
                        dialog.child(t!("bitlocker.unlocking").into_owned())
                    })
                    .when_some(form.feedback.as_ref(), |dialog, text| {
                        dialog.child(
                            error_line(text.clone()).debug_selector(|| "bitlocker-error".into()),
                        )
                    })
                    .buttons(actions),
            )
        })?;
        Some(
            deferred(anchored().position(point(px(0.), px(0.))).child(dialog))
                .with_priority(4)
                .into_any_element(),
        )
    }

    fn bitlocker_password_field(
        form: &UnlockForm,
        leaving: bool,
        busy: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let input = form.password.clone();
        let focused = !leaving && input.focus_handle(cx).is_focused(window);
        let revealed = !leaving && input.read(cx).password_revealed();
        let reveal_label = if revealed {
            t!("bitlocker.hide_password")
        } else {
            t!("bitlocker.show_password")
        }
        .into_owned();
        field_frame(focused)
            .debug_selector(|| "bitlocker-password".into())
            .gap(theme::s_4())
            .on_modifiers_changed(
                cx.listener(|_, _: &gpui::ModifiersChangedEvent, _, cx| cx.notify()),
            )
            .child(
                div()
                    .debug_selector(|| "bitlocker-password-input".into())
                    .flex_1()
                    .min_w_0()
                    .when(!leaving, |d| d.child(input.clone())),
            )
            .when(window.capslock().on, |field| {
                let label = t!("bitlocker.caps_lock").into_owned();
                field.child(
                    div()
                        .id("bitlocker-caps-lock")
                        .debug_selector(|| "bitlocker-caps-lock".into())
                        .a11y(gpui::Role::Status, label.clone())
                        .flex_none()
                        .tooltip(crate::workspace::tooltip(label))
                        .child(crate::assets::tinted(
                            Icon::CapsLock,
                            theme::icon(),
                            theme::text_muted(),
                        )),
                )
            })
            .child(
                IconButton::new(
                    "bitlocker-reveal",
                    if revealed { Icon::EyeOff } else { Icon::Eye },
                    reveal_label.clone(),
                )
                .size(IconButtonSize::Compact)
                .key_stop()
                .disabled(busy || leaving)
                .tooltip(crate::workspace::tooltip(reveal_label))
                .on_click(move |_, window, cx| {
                    input.update(cx, |input, cx| {
                        input.reveal_password(!input.password_revealed(), cx);
                        window.focus(&input.focus_handle(cx), cx);
                    });
                }),
            )
    }

    #[cfg(test)]
    pub(crate) fn unlocking_drive_for_test(&self) -> bool {
        self.bitlocker.attempt.is_some()
    }

    #[cfg(test)]
    pub(crate) fn bitlocker_open_for_test(&self) -> bool {
        self.bitlocker.dialog.is_open()
    }
}

impl UnlockForm {
    fn end_password_input(&mut self) {
        #[cfg(windows)]
        self.input_mode.take();
    }
}

fn bitlocker_preference(cx: &App) -> Option<bool> {
    SettingsStore::try_global(cx).and_then(|store| store.read(cx).settings.bitlocker_in_iris)
}

fn set_bitlocker_preference(enabled: bool, cx: &mut App) {
    SettingsStore::global(cx).update(cx, |store, cx| {
        store.update(|settings| settings.bitlocker_in_iris = Some(enabled), cx);
    });
}
