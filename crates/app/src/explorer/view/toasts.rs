//! The pane's toasts: the notice ("Copied 3 items", with Undo or another action), progress of
//! file operations and extraction, and errors, stacked in the paper's bottom-right.

use rust_i18n::t;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClickEvent, Context, FocusHandle, KeyBinding, Window, div, prelude::*, svg,
};

use super::super::{ErrorAction, Explorer};
use super::Tone;
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::op_center::{AdminAsk, AdminPhase, ToastDelays};
use crate::theme;

/// How long regular toasts stay before closing
const NOTICE_TTL: Duration = Duration::from_secs(5);
/// A notice with Undo stays longer, so there's time to reach the button.
const NOTICE_UNDO_TTL: Duration = Duration::from_secs(10);
/// Delay keys of the progress toasts (see [`ToastDelays`]).
const OPS_TOAST: &str = "ops";
const EXTRACT_TOAST: &str = "extract";

gpui::actions!(
    explorer,
    [
        /// Tab or Right in the error toast: its next button.
        ToastNext,
        /// Shift+Tab or Left in the error toast: its previous button.
        ToastPrev,
        /// Escape in the error toast: back to the list; the toast stays.
        ToastLeave
    ]
);

/// The key context of the error toast while the keyboard is on its buttons.
const TOAST_CONTEXT: &str = "Toast";

pub(in crate::explorer) fn bind_keys(cx: &mut App) {
    let toast = Some(TOAST_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("tab", ToastNext, toast),
        KeyBinding::new("right", ToastNext, toast),
        KeyBinding::new("shift-tab", ToastPrev, toast),
        KeyBinding::new("left", ToastPrev, toast),
        KeyBinding::new("escape", ToastLeave, toast),
    ]);
}

/// The keyboard's way to the error toast (#795): its buttons' focus handles, and whether the
/// error just shown takes the keyboard.
///
/// An operation that fails while the keyboard is in the file list (Delete on a file in use) puts
/// the keyboard on the toast, on Retry (or Sign in) when it offers one and Close otherwise, as
/// File Explorer's "File In Use" dialog takes it; Escape goes back to the list. The keyboard is
/// left alone anywhere else (a text box, a menu, a dialog, another pane), so a failure never
/// interrupts typing, and other errors (a folder that can't be listed) don't take it: F6 reaches
/// any error toast.
pub(crate) struct ErrorKeys {
    details: FocusHandle,
    action: FocusHandle,
    close: FocusHandle,
    /// A failed operation set the error: give it the keyboard when next drawn.
    take: bool,
}

impl ErrorKeys {
    pub(in crate::explorer) fn new(cx: &mut App) -> Self {
        Self {
            details: cx.focus_handle(),
            action: cx.focus_handle(),
            close: cx.focus_handle(),
            take: false,
        }
    }

    /// The error just shown should take the keyboard (see [`ErrorKeys`]).
    pub(in crate::explorer) fn take(&mut self) {
        self.take = true;
    }
}

/// The error toast's buttons for the keyboard: their focus handles in the order drawn, and what
/// a screen reader reads after a button's name (the error).
struct ToastKeys {
    handles: Vec<FocusHandle>,
    about: String,
}

impl Explorer {
    /// Regular toasts close after a while; errors and progress don't.
    pub(in crate::explorer) fn schedule_notice_dismiss(&mut self, cx: &mut Context<Self>) {
        let Some(notice) = self.notice.text.clone() else {
            return;
        };
        if self
            .notice
            .toast
            .timer
            .as_ref()
            .is_some_and(|(n, _)| *n == notice)
        {
            return;
        }
        let shown = notice.clone();
        let ttl = if self
            .notice
            .undo
            .as_ref()
            .is_some_and(|(text, _)| *text == notice)
            || self.notice.actions.iter().any(|a| a.text == notice)
        {
            NOTICE_UNDO_TTL
        } else {
            NOTICE_TTL
        };
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ttl).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice.text.as_deref() == Some(shown.as_str()) {
                    this.notice.text = None;
                    cx.notify();
                }
            });
        });
        self.notice.toast.timer = Some((notice, task));
    }

    /// Running file operation: current item, progress bar, cancel. Also drawn by other views
    /// that run an operation of their own (the Recycle Bin page).
    pub(crate) fn op_toast<V: 'static>(
        progress: &Arc<crate::shell::OpProgress>,
        verb: &'static str,
        cx: &mut Context<V>,
    ) -> AnyElement {
        Self::op_toast_with_queue(progress, verb, None, cx).element
    }

    fn op_toast_with_queue<V: 'static>(
        progress: &Arc<crate::shell::OpProgress>,
        verb: &'static str,
        queue: Option<(usize, usize)>,
        cx: &mut Context<V>,
    ) -> ToastCard {
        use std::sync::atomic::Ordering;
        let done = progress.done.load(Ordering::Relaxed);
        let total = progress.work_total.load(Ordering::Relaxed);
        let so_far = progress.work_done.load(Ordering::Relaxed);
        let cancelling = progress.cancel.load(Ordering::Relaxed);
        let op = t!(verb);
        // If the operation center has this job, use its text (percent, speed, time left) and
        // progress so both match.
        let job = crate::op_center::OpCenter::jobs(cx)
            .iter()
            .find(|job| Arc::ptr_eq(&job.progress, progress))
            .map(|job| {
                (
                    job.transfer_detail(queue).unwrap_or_else(|| {
                        t!("toast.op_detail", op = op, detail = job.detail()).into_owned()
                    }),
                    job.fraction(),
                    job.queued(),
                    job.asks(),
                )
            });
        if let Some((detail, fraction, queued, asks)) = job.filter(|_| !cancelling) {
            let cancel = Arc::clone(progress);
            return toast(
                "toast-ops",
                crate::op_center::op_icon(verb),
                detail,
                Tone::Normal,
                if asks {
                    Progress::Waiting
                } else {
                    fraction.map_or(
                        if queued {
                            Progress::Fraction(0.)
                        } else {
                            Progress::Indeterminate
                        },
                        Progress::Fraction,
                    )
                },
                vec![(
                    t!("toast.cancel"),
                    Box::new(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cancel.cancel.store(true, Ordering::Relaxed);
                        cx.notify();
                    })) as Listener,
                )],
            );
        }
        let text = if cancelling {
            t!("toast.op_cancelling", op = op).into_owned()
        } else if matches!(verb, "op.new_file" | "op.new_folder") {
            // One create has no enumeration phase or meaningful item count.
            format!("{op}…")
        } else if done == 0 {
            // Windows is still enumerating the items.
            t!("toast.op_preparing", op = op).into_owned()
        } else {
            t!(
                "toast.op_progress",
                op = op,
                done = iris_core::format::format_count(usize::try_from(done).unwrap_or(usize::MAX))
            )
            .into_owned()
        };
        let bar = if total > 0 && done > 0 {
            Progress::Fraction(so_far.min(total) as f32 / total as f32)
        } else {
            Progress::Indeterminate
        };
        let cancel = Arc::clone(progress);
        toast(
            "toast-ops",
            crate::op_center::op_icon(verb),
            text,
            Tone::Normal,
            bar,
            (!cancelling)
                .then(|| {
                    (
                        t!("toast.cancel"),
                        Box::new(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            cancel.cancel.store(true, Ordering::Relaxed);
                            cx.notify();
                        })) as Listener,
                    )
                })
                .into_iter()
                .collect(),
        )
    }

    /// Short message with Close, plus Undo when it reports an operation that can still be undone.
    fn notice_toast(&self, notice: &str, cx: &mut Context<Self>) -> ToastCard {
        let mut actions: Vec<(_, Listener)> = Vec::new();
        if let Some((_, id)) = self
            .notice
            .undo
            .as_ref()
            .filter(|(text, id)| text == notice && super::super::UndoHistory::has(cx, *id))
        {
            let id = *id;
            actions.push((
                t!("toast.undo"),
                Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    if this.quick_look.open {
                        window.focus(&this.look_confirmation_return_focus(cx), cx);
                    }
                    this.notice.text = None;
                    this.undo_op(id, cx);
                })),
            ));
        }
        for action in self.notice.actions.iter().filter(|a| a.text == notice) {
            let run = std::rc::Rc::clone(&action.run);
            actions.push((
                std::borrow::Cow::Owned(action.label.to_string()),
                Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.notice.text = None;
                    this.notice.actions.clear();
                    // After this view's update: the action may read it (the sidebar does).
                    let run = std::rc::Rc::clone(&run);
                    cx.defer(move |cx| run(cx));
                    cx.notify();
                })),
            ));
        }
        actions.push((
            t!("toast.close"),
            Box::new(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.notice.text = None;
                cx.notify();
            })),
        ));
        toast(
            "toast-notice",
            Icon::ArrowRight,
            notice.to_owned(),
            Tone::Normal,
            Progress::None,
            actions,
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "each toast and its actions, in order"
    )]
    pub(crate) fn render_toast_stack(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mut toasts = ToastStack::default();
        let view = cx.entity_id();
        // Progress toasts wait: short jobs are only in the operation center.
        if let Some(job) = self
            .archives.jobs
            // The one running; the others wait in the progress center.
            .first()
            .filter(|_| ToastDelays::shown(cx, view, EXTRACT_TOAST))
        {
            let p = job.progress;
            let progress = if p.total > 0 {
                Progress::Fraction(p.done.min(p.total) as f32 / p.total as f32)
            } else {
                Progress::Indeterminate
            };
            toasts.push(toast(
                "toast-extract",
                Icon::FolderPlus,
                if job.compress {
                    t!("toast.compressing", name = job.name).into_owned()
                } else {
                    t!("toast.extracting", name = job.name).into_owned()
                },
                Tone::Normal,
                progress,
                vec![(
                    t!("toast.cancel"),
                    Box::new(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.cancel_extract();
                        cx.notify();
                    })),
                )],
            ));
        }
        // Operations of this pane whose card asks to run items as administrator (#586), or waits
        // on the system's prompt after Continue.
        let admin: Vec<(u64, AdminAsk, Arc<crate::shell::OpProgress>, &'static str)> =
            crate::op_center::OpCenter::jobs(cx)
                .iter()
                .filter_map(|job| {
                    let ask = job.admin.as_ref().filter(|a| a.pane == view)?;
                    Some((job.id, ask.clone(), Arc::clone(&job.progress), job.verb))
                })
                .collect();
        if self.running.count() > 0 {
            // A card's own run shows on its card, and a dialog's in the dialog.
            let active = self.running.toast_progress();
            let own_card = self.admin_dialog_waiting()
                || active.is_some_and(|(progress, _, _)| {
                    admin.iter().any(|(_, _, p, _)| Arc::ptr_eq(p, progress))
                });
            if !own_card && ToastDelays::shown(cx, view, OPS_TOAST) {
                if let Some((progress, verb, queue)) = active {
                    toasts.push(Self::op_toast_with_queue(progress, verb, queue, cx));
                } else {
                    toasts.push(toast(
                        "toast-ops",
                        Icon::Copy,
                        t!("toast.ops_running").into_owned(),
                        Tone::Normal,
                        Progress::Indeterminate,
                        Vec::new(),
                    ));
                }
            }
        } else if let Some(notice) = &self.notice.text {
            toasts.push(self.notice_toast(notice, cx));
        }
        for (id, ask, progress, verb) in admin {
            // Approved: it runs, with the progress of any operation.
            if ask.phase == AdminPhase::Approving
                && progress.approved.load(std::sync::atomic::Ordering::Relaxed)
            {
                toasts.push(Self::op_toast_with_queue(&progress, verb, None, cx));
            } else {
                toasts.elements.push(admin_card(id, &ask, cx));
            }
        }
        if let Some(error) = &self.error {
            let action: Option<(_, Listener)> = self.error_action.as_ref().map(|a| {
                let label = match a {
                    ErrorAction::Retry(_) | ErrorAction::RetryOp(_) => t!("toast.retry"),
                    ErrorAction::Login(_) => t!("toast.login"),
                    ErrorAction::UnlockDrive(_) => t!("bitlocker.unlock"),
                    ErrorAction::OpenDefault(_) => t!("toast.open_default"),
                };
                let listener: Listener =
                    Box::new(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.run_error_action(window, cx);
                    }));
                (label, listener)
            });
            // The summary's full list: the names and reasons of every item that failed.
            let failures = self
                .error_failures
                .as_ref()
                .filter(|(text, _)| text == error)
                .map(|(_, list)| list);
            let details: Option<(_, Listener)> = failures.map(|list| {
                let label = if list.open {
                    t!("toast.failures_hide")
                } else {
                    t!("toast.failures_show", count = list.lines.len())
                };
                let listener: Listener = Box::new(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some((_, list)) = this.error_failures.as_mut() {
                        list.open = !list.open;
                    }
                    cx.notify();
                }));
                (label, listener)
            });
            if let Some(list) = failures.filter(|list| list.open) {
                toasts.elements.push(failure_list_card(&list.lines));
            }
            // Errors stay until dismissed (or the folder changes), so they can always be closed.
            let close: Listener = Box::new(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.error = None;
                this.error_action = None;
                cx.notify();
            }));
            let keys = ToastKeys {
                handles: self.error_buttons(),
                about: error.clone(),
            };
            let toast = toast_keyed(
                "toast-error",
                Icon::Close,
                error.clone(),
                Tone::Danger,
                Progress::None,
                details
                    .into_iter()
                    .chain(action)
                    .chain(std::iter::once((t!("toast.close"), close)))
                    .collect(),
                Some(&keys),
            );
            toasts.push(ToastCard {
                face: toast.face,
                // The keys of the toast's buttons (see `ErrorKeys`).
                element: div()
                    .key_context(TOAST_CONTEXT)
                    .on_action(cx.listener(|this, _: &ToastNext, window, cx| {
                        this.step_error_toast(true, window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &ToastPrev, window, cx| {
                        this.step_error_toast(false, window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &ToastLeave, window, cx| {
                        window.focus(&this.list_focus, cx);
                        cx.notify();
                    }))
                    .child(toast.element)
                    .into_any_element(),
            });
        }
        toasts.finish(self, cx)
    }

    /// Starts the delay of the progress toasts when a job begins and forgets it when the job ends.
    pub(crate) fn track_progress_toasts(&mut self, cx: &mut Context<Self>) {
        ToastDelays::track(cx, OPS_TOAST, self.running.count() > 0);
        ToastDelays::track(cx, EXTRACT_TOAST, !self.archives.jobs.is_empty());
    }

    /// The error toast's buttons as drawn, in order: the list of failed items, the action (Retry,
    /// Sign in...), Close. None while there is no error.
    fn error_buttons(&self) -> Vec<FocusHandle> {
        let Some(error) = &self.error else {
            return Vec::new();
        };
        let keys = &self.error_keys;
        let mut buttons = Vec::with_capacity(3);
        if self
            .error_failures
            .as_ref()
            .is_some_and(|(text, _)| text == error)
        {
            buttons.push(keys.details.clone());
        }
        if self.error_action.is_some() {
            buttons.push(keys.action.clone());
        }
        buttons.push(keys.close.clone());
        buttons
    }

    /// Tab, Shift+Tab and the arrows in the error toast: the next or previous button, round.
    fn step_error_toast(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let buttons = self.error_buttons();
        let count = buttons.len();
        if count == 0 {
            return;
        }
        let next = match buttons.iter().position(|b| b.is_focused(window)) {
            Some(at) if forward => (at + 1) % count,
            Some(at) => (at + count - 1) % count,
            None => 0,
        };
        window.focus(&buttons[next], cx);
        cx.notify();
    }

    /// Puts the keyboard on the error toast: on its action (Retry, Sign in...) when it offers one,
    /// else on Close. False when there is no error.
    pub(crate) fn focus_error_toast(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.error.is_none() {
            return false;
        }
        let keys = &self.error_keys;
        let target = if self.error_action.is_some() {
            keys.action.clone()
        } else {
            keys.close.clone()
        };
        window.focus(&target, cx);
        cx.notify();
        true
    }

    /// Whether the keyboard is on the error toast (F6, `workspace/sidebar_keys.rs`).
    pub(crate) fn error_toast_held(&self, window: &Window) -> bool {
        self.error_buttons().iter().any(|b| b.is_focused(window))
    }

    /// Whether an error toast is up (F6 goes there only then).
    pub(crate) fn error_toast_shown(&self) -> bool {
        self.error.is_some()
    }

    /// Each frame: an operation's failure takes the keyboard from the list (see [`ErrorKeys`]),
    /// and the keyboard left on a button that is gone (the toast closed, Retry ran) goes back to
    /// the list, or to Close while the toast is still up.
    pub(super) fn sync_error_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let take = std::mem::take(&mut self.error_keys.take);
        let keys = &self.error_keys;
        let held = [&keys.details, &keys.action, &keys.close]
            .into_iter()
            .find(|h| h.is_focused(window))
            .cloned();
        if let Some(held) = held {
            if !self.error_buttons().contains(&held) {
                if self.error.is_some() {
                    let close = self.error_keys.close.clone();
                    window.focus(&close, cx);
                } else {
                    window.focus(&self.list_focus, cx);
                }
            }
            return;
        }
        if take && self.error.is_some() && self.list_focus.is_focused(window) {
            self.focus_error_toast(window, cx);
        }
    }
}

type Listener = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

struct ToastFace {
    id: &'static str,
    icon: Icon,
    text: String,
    tone: Tone,
    progress: Progress,
    labels: Vec<std::borrow::Cow<'static, str>>,
}

impl ToastFace {
    fn leaving(&self, id: gpui::ElementId) -> AnyElement {
        let actions = self
            .labels
            .iter()
            .cloned()
            .map(|label| {
                let noop: Listener = Box::new(|_, _, _| {});
                (label, noop)
            })
            .collect();
        crate::motion::notification_leave(
            toast_body(
                self.id,
                self.icon,
                self.text.clone(),
                self.tone,
                self.progress,
                actions,
                None,
            ),
            id,
        )
    }
}

struct ToastCard {
    element: AnyElement,
    face: Option<ToastFace>,
}

#[derive(Default)]
struct ToastStack {
    elements: Vec<AnyElement>,
    faces: Vec<(usize, ToastFace)>,
}

impl ToastStack {
    fn push(&mut self, card: ToastCard) {
        if let Some(face) = card.face {
            self.faces.push((self.elements.len(), face));
        }
        self.elements.push(card.element);
    }

    fn finish(mut self, explorer: &mut Explorer, cx: &mut Context<Explorer>) -> Option<AnyElement> {
        let last = std::mem::take(&mut explorer.notice.toast.shown);
        let has = |face: &ToastFace| self.faces.iter().any(|(_, live)| live.id == face.id);
        let gone: Vec<_> = last.into_iter().filter(|(_, face)| !has(face)).collect();
        if !gone.is_empty() {
            crate::motion::Leaving::start(
                explorer,
                gone,
                |view| &mut view.notice.toast.closing,
                cx,
            );
        }
        if let Some(ghost) = &mut explorer.notice.toast.closing {
            ghost.value.retain(|(_, face)| !has(face));
            for (ix, face) in &ghost.value {
                self.elements.insert(
                    (*ix).min(self.elements.len()),
                    face.leaving(ghost.id(face.id)),
                );
            }
        }
        explorer.notice.toast.shown = self.faces;
        (!self.elements.is_empty()).then(|| {
            crate::motion::corner_card(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::s_8())
                    .children(self.elements),
            )
        })
    }
}

/// Toast progress bar
#[derive(Clone, Copy)]
pub(crate) enum Progress {
    None,
    /// Waits for the user's answer, with nothing done yet: an empty track
    Waiting,
    /// Unknown remaining time: draw a fixed-length segment
    Indeterminate,
    Fraction(f32),
}

/// An error toast with Close, for views outside the file list (the Recycle Bin page). The
/// keyboard can be put on Close with `close`, and a screen reader reads the message after its
/// name (#795).
pub(crate) fn error_toast_keyed(
    id: &'static str,
    text: String,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    close: &FocusHandle,
) -> AnyElement {
    let keys = ToastKeys {
        handles: vec![close.clone()],
        about: text.clone(),
    };
    toast_keyed(
        id,
        Icon::Close,
        text,
        Tone::Danger,
        Progress::None,
        vec![(t!("toast.close"), Box::new(on_close) as Listener)],
        Some(&keys),
    )
    .element
}

/// An operation's card asking to run items as administrator (#586): what was its progress toast,
/// on the card's own neutral surface (it asks, it isn't an error). The UAC shield, in its own
/// colors; the sentence naming what and where ("Copying to “Program Files” needs administrator
/// permission"); under it, fainter, how many items wait and how many are done (or the item's
/// name, for one) with the answers beside it, the shield on Continue in the accent and Skip when
/// there are several items; Cancel is the card's ✕. After Continue the line says that the system's
/// prompt waits, and after a "no" there that nothing changed. It stays until answered.
fn admin_card(id: u64, ask: &AdminAsk, cx: &mut Context<Explorer>) -> AnyElement {
    use crate::components::{IconButton, IconButtonSize, uac_shield};
    const ID: &str = "toast-admin";
    let sentence = super::super::elevate::sentence(&ask.op);
    let status = super::super::elevate::status(ask);
    let asks = ask.asks();
    // A lone item's name gives way to the answers (cut in the middle); counts and messages don't.
    let names_item = ask.phase == AdminPhase::Asking && ask.of <= 1;
    let ix = usize::try_from(id).unwrap_or(0);
    let answers = if asks {
        Some(admin_answers(id, ask.of > 1, cx))
    } else {
        None
    };
    let close = asks.then(|| {
        IconButton::new(("toast-admin-cancel", ix), Icon::Close, t!("toast.cancel"))
            .size(IconButtonSize::Small)
            .quiet()
            .into_div()
            .debug_selector(move || format!("{ID}-cancel"))
            .flex_none()
            // Cancel: the items stay as they are, and the job is the failure it was.
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                crate::op_center::OpCenter::decline_admin(cx, id);
                cx.notify();
            }))
    });
    let body = div()
        .id(("toast-admin", ix))
        .debug_selector(move || ID.to_owned())
        .a11y_live(gpui::Role::Status, format!("{sentence} {status}"))
        .px(theme::s_16())
        .py(theme::s_12())
        .map(|el| theme::notification_surface(el, theme::overlay()))
        .flex()
        .gap(theme::s_8())
        .child(div().pt(theme::s_2()).child(uac_shield(theme::icon())))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::s_4())
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(theme::s_8())
                        .child(
                            div()
                                .debug_selector(|| format!("{ID}-text"))
                                .flex_1()
                                .min_w_0()
                                .line_clamp(2)
                                .text_ellipsis()
                                .child(sentence),
                        )
                        .children(close),
                )
                .child(
                    // The line under it, with the answers beside it; when the two don't fit side
                    // by side, the answers go under it, at the right.
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(theme::s_8())
                        .gap_y(theme::s_8())
                        .child(
                            div()
                                .debug_selector(|| format!("{ID}-status"))
                                .when(names_item, gpui::Styled::flex_1)
                                .when(!names_item, gpui::Styled::flex_auto)
                                .min_w_0()
                                .text_size(theme::fs_12())
                                .text_color(theme::text_muted())
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_middle()
                                .child(status),
                        )
                        .children(answers),
                ),
        );
    crate::motion::notification_enter(
        body,
        gpui::ElementId::Name(format!("{ID}-{id}-appear").into()),
    )
}

/// The card's answers: Continue, with the UAC shield, in the accent; Skip beside it when the card
/// is about several items (`several`), which leaves them as they are.
fn admin_answers(id: u64, several: bool, cx: &mut Context<Explorer>) -> AnyElement {
    use crate::components::{Button, ButtonVariant};
    let ix = usize::try_from(id).unwrap_or(0);
    div()
        .debug_selector(|| "toast-admin-actions".to_owned())
        .ml_auto()
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::s_8())
        .child(
            Button::new(
                ("toast-admin-continue", ix),
                t!("elevate.continue").into_owned(),
            )
            .variant(ButtonVariant::Primary)
            .uac_shield()
            .selector("toast-admin-continue")
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.continue_admin(id, cx);
            })),
        )
        .when(several, |d| {
            d.child(
                Button::new(("toast-admin-skip", ix), t!("elevate.skip").into_owned())
                    .selector("toast-admin-skip")
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        crate::op_center::OpCenter::decline_admin(cx, id);
                        cx.notify();
                    })),
            )
        })
        .into_any_element()
}

#[cfg(feature = "plugins")]
pub(crate) fn plugin_notification_toast(
    text: String,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    toast(
        "plugin-notice-toast",
        Icon::Info,
        text,
        Tone::Normal,
        Progress::None,
        vec![(t!("toast.close"), Box::new(on_close))],
    )
    .element
}

pub(crate) fn extension_install_toast(
    id: &'static str,
    text: String,
    progress: Progress,
    failure: bool,
) -> AnyElement {
    toast(
        id,
        Icon::KfDownload,
        text,
        if failure { Tone::Danger } else { Tone::Normal },
        progress,
        Vec::new(),
    )
    .element
}

/// A toast that rises in when it first shows up.
pub(crate) fn comparison_toast(
    count: Option<usize>,
    select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (text, progress) = match count {
        None => (t!("compare.working").into_owned(), Progress::Indeterminate),
        Some(0) => (t!("compare.same").into_owned(), Progress::None),
        Some(count) => (tn!("compare.differ", count).into_owned(), Progress::None),
    };
    let mut actions: Vec<(_, Listener)> = Vec::new();
    if count.is_some_and(|count| count > 0) {
        actions.push((t!("compare.select_tip"), Box::new(select)));
    }
    actions.push((t!("toast.close"), Box::new(close)));
    toast(
        "toast-compare",
        Icon::Compare,
        text,
        Tone::Normal,
        progress,
        actions,
    )
    .element
}

fn toast(
    id: &'static str,
    icon: Icon,
    text: String,
    tone: Tone,
    progress: Progress,
    actions: Vec<(std::borrow::Cow<'static, str>, Listener)>,
) -> ToastCard {
    toast_keyed(id, icon, text, tone, progress, actions, None)
}

/// [`toast`] whose buttons the keyboard can reach (`keys`, the error toast's).
fn toast_keyed(
    id: &'static str,
    icon: Icon,
    text: String,
    tone: Tone,
    progress: Progress,
    actions: Vec<(std::borrow::Cow<'static, str>, Listener)>,
    keys: Option<&ToastKeys>,
) -> ToastCard {
    let face = crate::motion::enabled().then(|| ToastFace {
        id,
        icon,
        text: text.clone(),
        tone,
        progress,
        labels: actions.iter().map(|(label, _)| label.clone()).collect(),
    });
    let element = crate::motion::notification_enter(
        toast_body(id, icon, text, tone, progress, actions, keys),
        gpui::ElementId::Name(format!("{id}-appear").into()),
    );
    ToastCard { element, face }
}

/// Every item an error summarized, name and reason each, scrolling when there are many (#575).
fn failure_list_card(lines: &std::sync::Arc<[String]>) -> AnyElement {
    div()
        .id("toast-failures")
        .debug_selector(|| "toast-failures".to_owned())
        .max_h(crate::theme::scaled_px(220.))
        .overflow_y_scroll()
        .px(theme::s_16())
        .py(theme::s_8())
        .flex()
        .flex_col()
        .gap(theme::s_4())
        .map(|el| theme::notification_surface(el, theme::overlay()))
        .text_size(theme::fs_12())
        .text_color(theme::text_muted())
        .children(lines.iter().map(|line| div().child(line.clone())))
        .into_any_element()
}

fn toast_body(
    id: &'static str,
    icon: Icon,
    text: String,
    tone: Tone,
    progress: Progress,
    actions: Vec<(std::borrow::Cow<'static, str>, Listener)>,
    keys: Option<&ToastKeys>,
) -> AnyElement {
    let danger = tone == Tone::Danger;
    let a11y_role = if danger {
        gpui::Role::Alert
    } else {
        gpui::Role::Status
    };
    // Errors read like a WinUI InfoBar (critical): a soft red fill, the message in regular ink
    // and only the icon in the danger color. A red paragraph is hard to read and looks alarming.
    let glyph = if danger {
        // The "i" upside down is an exclamation mark in a circle, the error glyph.
        svg()
            .path(Icon::Info.path())
            .with_transformation(gpui::Transformation::rotate(gpui::radians(
                std::f32::consts::PI,
            )))
            .text_color(theme::danger())
    } else {
        svg().path(icon.path()).text_color(theme::text_muted())
    };
    // Messages are read out when they appear; progress text changes too often for that, so a
    // reader finds it by moving there (the bar below reports the percentage).
    let toast = div().id(id);
    let toast = if matches!(progress, Progress::None) {
        toast.a11y_live(a11y_role, text.clone())
    } else {
        toast.a11y(a11y_role, text.clone())
    };
    toast
        .occlude()
        .flex()
        .flex_col()
        .gap(theme::s_8())
        .px(theme::s_16())
        .py(theme::s_12())
        .map(|el| {
            let fill = if danger {
                theme::danger_surface()
            } else {
                theme::overlay()
            };
            theme::notification_surface(el, fill).when(danger, |el| {
                el.border_color(theme::danger()).child(theme::inner_glow(
                    theme::danger(),
                    theme::r_12(),
                    theme::s_16(),
                    0.19,
                ))
            })
        })
        .child(toast_row(
            id,
            glyph.size(theme::icon()).flex_none(),
            text,
            actions,
            matches!(progress, Progress::None),
            keys,
        ))
        .children(
            match progress {
                Progress::None => None,
                Progress::Waiting => Some((0., None)),
                Progress::Indeterminate => Some((0.3, None)),
                Progress::Fraction(f) => Some((f, Some(f))),
            }
            .map(|(fraction, known)| {
                div()
                    .id("toast-progress")
                    .a11y_progress(known)
                    .h(theme::s_4())
                    .w_full()
                    .rounded(theme::R_FULL)
                    .bg(theme::line())
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .rounded(theme::R_FULL)
                            .bg(theme::signal())
                            .debug_selector(|| "toast-bar".to_owned())
                            .w(gpui::relative(fraction)),
                    )
            }),
        )
        .into_any_element()
}

/// Most lines a toast's message takes before it ends in "…". With the buttons out of the way the
/// message has about 300 px, so six lines hold some 250 characters: an error naming a long full
/// path still reads whole, and even a clamped toast stays under 200 px tall.
const TOAST_LINES: usize = 6;

/// A toast's icon and message, then its buttons. The buttons move below longer messages
/// so that the text can use the card's full width. Transfer metrics wrap without a line limit.
fn toast_row(
    id: &'static str,
    glyph: impl IntoElement,
    text: String,
    actions: Vec<(std::borrow::Cow<'static, str>, Listener)>,
    clamp_message: bool,
    keys: Option<&ToastKeys>,
) -> impl IntoElement {
    let buttons = (!actions.is_empty()).then(|| {
        div()
            .debug_selector(move || format!("{id}-actions"))
            .ml_auto()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_8())
            .children(
                actions
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (label, on_click))| {
                        let key = keys.and_then(|k| Some((k.handles.get(ix)?, k.about.as_str())));
                        toast_button(id, ix, label.into_owned(), on_click, key)
                    }),
            )
    });
    let row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(theme::s_8())
        .gap_y(theme::s_4());
    row.child(
        // Grows from the message's own width (not `flex_1`'s zero basis), so a message too wide
        // to sit beside the buttons pushes them to the next line.
        div()
            .flex_auto()
            .min_w_0()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(glyph)
            .child({
                let message = div().debug_selector(move || format!("{id}-text")).min_w_0();
                let message = if clamp_message {
                    message.line_clamp(TOAST_LINES).text_ellipsis()
                } else {
                    message.whitespace_normal()
                };
                message.child(text)
            }),
    )
    .children(buttons)
}

/// One of a toast's buttons: quiet text that lights up on hover. With `key` (its focus handle and
/// the toast's message) the keyboard can be put on it, Space and Enter press it, and a screen
/// reader reads the message after its name. It is no Tab stop of the window: the toast's own keys
/// move between its buttons.
fn toast_button(
    id: &'static str,
    ix: usize,
    label: String,
    on_click: Listener,
    key: Option<(&FocusHandle, &str)>,
) -> AnyElement {
    let button = crate::components::Button::new(("toast-action", ix), label)
        .variant(crate::components::ButtonVariant::Subtle)
        .selector(format!("{id}-action-{ix}"))
        .on_click(on_click);
    match key {
        Some((focus, about)) => button
            .track_focus(focus)
            .into_div()
            .aria_description(about.to_owned())
            .into_any_element(),
        None => button.into_any_element(),
    }
}

/// The pane's notice: its text, what it offers (Undo, another action) and the toast showing it.
/// Operations and the workspace set the text and the offers; the toast is this module's.
pub(crate) struct Notice {
    /// Status bar message, e.g. "Copied 3 items".
    pub(crate) text: Option<String>,
    /// Undo offered on the notice: the notice text it belongs to and the undo id. Ignored once
    /// the notice shows something else.
    pub(crate) undo: Option<(String, u64)>,
    /// Actions for the current notice, in display order.
    pub(crate) actions: Vec<super::super::NoticeAction>,
    /// The toast's timer and fade.
    pub(crate) toast: NoticeToast,
}

impl Notice {
    pub(in crate::explorer) const fn new() -> Self {
        Self {
            text: None,
            undo: None,
            actions: Vec::new(),
            toast: NoticeToast::new(),
        }
    }
}

/// Notice timeout and the rendered cards that may still need to fade out.
pub(crate) struct NoticeToast {
    /// The notice counting down to close, and its timer.
    timer: Option<(String, gpui::Task<()>)>,
    /// Cards drawn last frame, and those retaining their layout while fading out.
    shown: Vec<(usize, ToastFace)>,
    closing: Option<crate::motion::Leaving<Vec<(usize, ToastFace)>>>,
}

impl NoticeToast {
    pub(super) const fn new() -> Self {
        Self {
            timer: None,
            shown: Vec::new(),
            closing: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn closing_notice(&self) -> Option<String> {
        self.closing
            .as_ref()?
            .value
            .iter()
            .find(|(_, face)| face.id == "toast-notice")
            .map(|(_, face)| face.text.clone())
    }
}
