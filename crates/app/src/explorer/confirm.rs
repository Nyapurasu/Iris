//! Confirmation dialogs: before recycling (when enabled), before deleting permanently, on
//! extension changes, and about items a copy or move kept back because the destination can't
//! keep some of their properties. The name conflict dialog of copies and moves
//! (`conflict_dialog.rs`) keeps its state here too, so either one open owns the keyboard.
//!
//! Covers the whole window like Quick Look. As in File Explorer's dialogs (#564) the keyboard
//! starts on the confirm button; Left, Right, Tab and Shift+Tab move it between the buttons (with
//! the focus ring), Enter presses the button it is on and Space does on the release (like a button
//! in Windows). Y confirms and N cancels wherever it is (the access keys of Explorer's dialogs);
//! Esc or clicking outside cancels. The dialog owns the keyboard while it is open: nothing reaches
//! the list behind it.
//! Permanent delete always asks here, so the Windows copy engine never shows its own prompt.

use std::collections::VecDeque;
use std::path::PathBuf;

use gpui::{
    App, ClickEvent, Context, FocusHandle, KeyBinding, KeyDownEvent, KeyUpEvent, SharedString,
    Window, actions, anchored, deferred, point, prelude::*, px,
};
use rust_i18n::t;

use super::Explorer;
use super::bin_ask;
use super::ops::{OpFollowUp, PropertiesAsk};
use crate::components::dialog::{DialogNext, DialogPrev};
use crate::shell::{BinAnswer, BinQuestion, FileOp};
use crate::theme;

actions!(
    explorer,
    [
        /// Enter with no button focused: presses the default one.
        ConfirmOk,
        /// Y: confirms, where that is the default.
        ConfirmYes,
        ConfirmCancel
    ]
);

const CONTEXT: &str = "ConfirmDialog";

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("enter", ConfirmOk, Some(CONTEXT)),
        KeyBinding::new("escape", ConfirmCancel, Some(CONTEXT)),
        // The access keys of Explorer's Yes / No dialogs; also with Shift, still held down from
        // the Shift+Delete that asked (#2469).
        KeyBinding::new("y", ConfirmYes, Some(CONTEXT)),
        KeyBinding::new("shift-y", ConfirmYes, Some(CONTEXT)),
        KeyBinding::new("n", ConfirmCancel, Some(CONTEXT)),
        KeyBinding::new("shift-n", ConfirmCancel, Some(CONTEXT)),
        // Like Explorer's: the arrows go from button to button as Tab does, round the dialog.
        KeyBinding::new("left", DialogPrev, Some(CONTEXT)),
        KeyBinding::new("right", DialogNext, Some(CONTEXT)),
    ]);
}

/// One of the dialog's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConfirmButton {
    Ok,
    Cancel,
    /// The third answer, between the two, in the dialog that has one: the question about items
    /// that don't fit the Recycle Bin.
    Between,
}

/// The keyboard in a confirmation with a confirm and a cancel button (see the module docs): its
/// focus handles, and the button Space is held down on.
pub(crate) struct ConfirmKeys {
    /// The dialog's own focus, which keeps Tab inside; it has the keyboard after a click on the
    /// panel, and then `default` acts as the button it is on.
    pub(crate) scope: FocusHandle,
    pub(crate) ok: FocusHandle,
    pub(crate) cancel: FocusHandle,
    between: FocusHandle,
    /// The button the dialog opens on.
    default: ConfirmButton,
    /// Space went down on this button: drawn pressed, and its release presses it.
    space_down: Option<ConfirmButton>,
}

impl ConfirmKeys {
    pub(crate) fn new(cx: &mut App) -> Self {
        Self {
            scope: cx.focus_handle(),
            ok: cx.focus_handle(),
            cancel: cx.focus_handle(),
            between: cx.focus_handle(),
            default: ConfirmButton::Ok,
            space_down: None,
        }
    }

    /// The button the keyboard is on.
    fn keyboard_on(&self, window: &Window) -> Option<ConfirmButton> {
        if self.cancel.is_focused(window) {
            Some(ConfirmButton::Cancel)
        } else if self.ok.is_focused(window) {
            Some(ConfirmButton::Ok)
        } else if self.between.is_focused(window) {
            Some(ConfirmButton::Between)
        } else if self.scope.is_focused(window) {
            Some(self.default)
        } else {
            None
        }
    }

    /// Whether `button` is drawn pressed: Space is held down on it.
    pub(crate) fn pressed(&self, button: ConfirmButton) -> bool {
        self.space_down == Some(button)
    }

    /// Lets a held Space go without pressing anything. Returns whether one was held.
    pub(crate) const fn let_go(&mut self) -> bool {
        self.space_down.take().is_some()
    }
}

/// Gives a confirmation's panel its keys (see the module docs), for the view `T` that shows it:
/// `keys` finds the open confirmation's [`ConfirmKeys`] (`None` while none is open, one fading
/// out included), and `press` presses one of its buttons. The same code for every such dialog,
/// so they all answer the keyboard alike (#844).
pub(crate) fn confirm_keys<T: 'static>(
    dialog: crate::components::Dialog,
    keys: fn(&mut T) -> Option<&mut ConfirmKeys>,
    press: fn(&mut T, ConfirmButton, &mut Window, &mut Context<T>),
    cx: &mut Context<T>,
) -> crate::components::Dialog {
    dialog
        .key_context(CONTEXT)
        .on_action(cx.listener(move |this, _: &ConfirmOk, window, cx| {
            let default = keys(this).map_or(ConfirmButton::Ok, |keys| keys.default);
            press(this, default, window, cx);
        }))
        .on_action(cx.listener(move |this, _: &ConfirmYes, window, cx| {
            if keys(this).is_some_and(|keys| keys.default == ConfirmButton::Ok) {
                press(this, ConfirmButton::Ok, window, cx);
            }
        }))
        .on_action(cx.listener(move |this, _: &ConfirmCancel, window, cx| {
            press(this, ConfirmButton::Cancel, window, cx);
        }))
        // A key bound to moving the focus reaches the dialog as its action, not as a key: it
        // lets a held Space go too, and the focus still moves.
        .capture_action(cx.listener(move |this, _: &DialogNext, _, cx| {
            let_space_go(this, keys, cx);
        }))
        .capture_action(cx.listener(move |this, _: &DialogPrev, _, cx| {
            let_space_go(this, keys, cx);
        }))
        .capture_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            confirm_key_down(this, (keys, press), event, window, cx);
        }))
        .capture_key_up(cx.listener(move |this, event: &KeyUpEvent, window, cx| {
            confirm_key_up(this, (keys, press), event, window, cx);
        }))
}

/// How [`confirm_keys`] reaches a view's confirmation: its keys, and pressing a button.
type ConfirmOf<T> = (
    fn(&mut T) -> Option<&mut ConfirmKeys>,
    fn(&mut T, ConfirmButton, &mut Window, &mut Context<T>),
);

/// Lets a held Space go without pressing anything.
fn let_space_go<T: 'static>(
    this: &mut T,
    keys: fn(&mut T) -> Option<&mut ConfirmKeys>,
    cx: &mut Context<T>,
) {
    if keys(this).is_some_and(ConfirmKeys::let_go) {
        cx.notify();
    }
}

/// Space and Enter press the button the keyboard is on, never one it isn't on (#564): Enter on
/// the press, like a default button, Space on the release, like a button in Windows. Taken
/// before the button sees the key (the capture phase), so the button doesn't press itself too,
/// and kept from the list behind (Quick Look). Another key lets a held Space go. Shift makes no
/// difference: after Shift+Delete it is often still down (#1609).
fn confirm_key_down<T: 'static>(
    this: &mut T,
    (keys, press): ConfirmOf<T>,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<T>,
) {
    let Some(confirm) = keys(this) else {
        return;
    };
    let held = gpui::Modifiers {
        shift: false,
        ..event.keystroke.modifiers
    };
    let plain = !held.modified();
    match event.keystroke.key.as_str() {
        "space" if plain => {
            cx.stop_propagation();
            // The button shows pressed while the key is down (a held key repeats: once).
            if confirm.space_down.is_none()
                && let Some(button) = confirm.keyboard_on(window)
            {
                confirm.space_down = Some(button);
                cx.notify();
            }
        }
        "enter" if plain => {
            if let Some(button) = confirm.keyboard_on(window) {
                cx.stop_propagation();
                press(this, button, window, cx);
            }
        }
        _ => {
            if confirm.let_go() {
                cx.notify();
            }
        }
    }
}

/// The release of a Space that went down in the dialog presses the button it went down on, if
/// the keyboard is still there. A release alone presses nothing.
fn confirm_key_up<T: 'static>(
    this: &mut T,
    (keys, press): ConfirmOf<T>,
    event: &KeyUpEvent,
    window: &mut Window,
    cx: &mut Context<T>,
) {
    if event.keystroke.key != "space" {
        return;
    }
    let Some(confirm) = keys(this) else {
        return;
    };
    let Some(pressed) = confirm.space_down.take() else {
        return;
    };
    cx.stop_propagation();
    if confirm.keyboard_on(window) == Some(pressed) {
        press(this, pressed, window, cx);
    } else {
        cx.notify();
    }
}

/// Operation to run on confirm.
pub(crate) enum ConfirmAction {
    DeleteBatchPreset {
        name: String,
        return_focus: FocusHandle,
    },
    /// File operation (delete, rename); `follow` decides the selection afterwards
    Op(FileOp, OpFollowUp),
    /// Recycle `recycle` and permanently delete `purge`, which are where there is no Recycle
    /// Bin.
    NoBin {
        recycle: Vec<PathBuf>,
        purge: Vec<PathBuf>,
        follow: OpFollowUp,
    },
    /// Copy or move again, without the properties the destination can't keep, the items kept
    /// back for them; cancelling skips them (#613).
    DropProperties(Box<PropertiesAsk>),
    /// Run a rename or a new item refused for lack of permission again, as administrator (#586).
    /// Confirming keeps the dialog up while the system's prompt is: a "no" there comes back to
    /// it, anything else closes it.
    Elevate(Box<AdminDialog>),
    /// Delete items that don't fit the Recycle Bin permanently, and recycle the rest; the delete
    /// waits for the answer, with nothing moved (#1132).
    Bin(Box<bin_ask::Ask>),
}

/// The dialog asking to run a rename or a new item as administrator (#586).
pub(crate) struct AdminDialog {
    op: FileOp,
    /// The item's kind, for its icon.
    kind: iris_core::filetype::FileKind,
    wait: AdminWait,
}

/// Where the dialog asking for administrator permission stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdminWait {
    /// It asks: Continue, or Cancel.
    Asking,
    /// Continue was pressed: the system's prompt is up, and the buttons wait.
    Approving,
    /// The operation ran (or failed as administrator): the dialog closes.
    Finished,
}

impl ConfirmAction {
    /// What the button that doesn't confirm says: Skip for items left out, Cancel otherwise.
    fn cancel_label(&self) -> SharedString {
        match self {
            Self::DropProperties(_) => t!("conflict.skip"),
            Self::DeleteBatchPreset { .. }
            | Self::Op(..)
            | Self::NoBin { .. }
            | Self::Bin(_)
            | Self::Elevate(_) => t!("confirm.cancel"),
        }
        .into_owned()
        .into()
    }
}

/// Why items to recycle would be deleted permanently instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoBinWhy {
    /// Their drive has no Recycle Bin (or it is turned off).
    NoBin,
    /// Each is bigger than its drive's Recycle Bin may hold.
    TooBig,
}

pub(crate) struct Confirm {
    /// The Recycle Bin covers this tab's normal list while a drop is confirmed.
    bin_focus: Option<FocusHandle>,
    title: SharedString,
    body: SharedString,
    ok: SharedString,
    /// Use the danger color for the confirm button (delete)
    danger: bool,
    action: ConfirmAction,
    /// The dialog's own focus, which keeps Tab inside; it has the keyboard after a click on the
    /// panel, and then the confirm button acts as the default.
    focus: FocusHandle,
    ok_focus: FocusHandle,
    cancel_focus: FocusHandle,
    between_focus: FocusHandle,
    /// Space went down on this button: drawn pressed, and its release presses it.
    space_down: Option<ConfirmButton>,
}

impl Confirm {
    /// The button the keyboard is on.
    fn keyboard_on(&self, window: &Window) -> Option<ConfirmButton> {
        if self.between_focus.is_focused(window) {
            Some(ConfirmButton::Between)
        } else if self.cancel_focus.is_focused(window) {
            Some(ConfirmButton::Cancel)
        } else if self.ok_focus.is_focused(window) || self.focus.is_focused(window) {
            Some(ConfirmButton::Ok)
        } else {
            None
        }
    }
}

/// The confirmation dialog's own state: the one open and a cancelled one fading out. Only this
/// module changes it; tests see the fading one.
pub(crate) struct ConfirmDialog {
    /// Confirmation before a delete, extension change, or other file operation.
    pub(crate) dialog: crate::components::DialogSlot<Confirm>,
    /// The name conflict dialog of copies and moves, open or waiting to ask.
    pub(super) conflicts: super::conflict_dialog::Asks,
    /// Deletes waiting to ask about items that don't fit the Recycle Bin.
    bin_asks: VecDeque<Box<bin_ask::Ask>>,
}

impl ConfirmDialog {
    pub(super) const fn new() -> Self {
        Self {
            dialog: crate::components::DialogSlot::new(),
            conflicts: super::conflict_dialog::Asks::new(),
            bin_asks: VecDeque::new(),
        }
    }

    /// A dialog is open (not one fading out): a confirmation or the name conflict dialog.
    pub(crate) const fn is_open(&self) -> bool {
        self.dialog.is_open() || self.conflicts.is_open()
    }
}

impl Explorer {
    pub(super) fn ask(
        &mut self,
        title: String,
        body: String,
        ok: String,
        danger: bool,
        action: ConfirmAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bin_focus = if self.page == Some(iris_core::NavPage::RecycleBin) {
            window.focused(cx)
        } else {
            None
        };
        let ok_focus = cx.focus_handle();
        let cancel_focus = cx.focus_handle();
        window.focus(
            if matches!(
                action,
                ConfirmAction::DeleteBatchPreset { .. }
                    | ConfirmAction::Bin(_)
                    | ConfirmAction::NoBin { .. }
            ) {
                &cancel_focus
            } else {
                &ok_focus
            },
            cx,
        );
        self.confirm_dialog.dialog.show(Confirm {
            bin_focus,
            title: title.into(),
            body: body.into(),
            ok: ok.into(),
            danger,
            action,
            focus: cx.focus_handle(),
            ok_focus,
            cancel_focus,
            between_focus: cx.focus_handle(),
            space_down: None,
        });
        cx.notify();
    }

    /// Always ask before a permanent delete (replaces the Windows prompt).
    pub(super) fn ask_delete_permanently(
        &mut self,
        paths: Vec<PathBuf>,
        follow: OpFollowUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let body = match paths.as_slice() {
            [one] => t!(
                "recycle.confirm_purge_one",
                name = one
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            ),
            many => t!(
                "recycle.confirm_purge_many",
                count = iris_core::format::format_count(many.len())
            ),
        }
        .into_owned();
        self.ask(
            t!("recycle.confirm_purge_title").into_owned(),
            body,
            t!("recycle.purge").into_owned(),
            true,
            ConfirmAction::Op(
                FileOp::Delete {
                    paths,
                    recycle: false,
                },
                follow,
            ),
            window,
            cx,
        );
    }

    /// Some items to recycle can't go to the Recycle Bin: where Windows has none (network share,
    /// USB stick), or too big for it. They would be deleted permanently, so ask like a permanent
    /// delete, naming why.
    pub(super) fn ask_no_recycle_bin(
        &mut self,
        recycle: Vec<PathBuf>,
        purge: Vec<PathBuf>,
        why: NoBinWhy,
        follow: OpFollowUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let body = no_bin_text(why, &purge, recycle.len());
        self.ask(
            t!("recycle.confirm_purge_title").into_owned(),
            body,
            t!("recycle.purge").into_owned(),
            true,
            ConfirmAction::NoBin {
                recycle,
                purge,
                follow,
            },
            window,
            cx,
        );
    }

    /// Asks about the items a recycle kept back as too big for the Recycle Bin (`too_big_ask`):
    /// Delete removes exactly those, permanently; Cancel leaves them. Called during render, since
    /// the dialog takes focus, and only once no other dialog is open.
    pub(super) fn poll_too_big_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_dialog.is_open() {
            return;
        }
        if let Some((purge, follow)) = self.no_bin_asks.pop_front() {
            self.ask_no_recycle_bin(Vec::new(), purge, NoBinWhy::NoBin, follow, window, cx);
            return;
        }
        let Some((purge, follow)) = self.too_big_ask.take() else {
            return;
        };
        self.ask_no_recycle_bin(Vec::new(), purge, NoBinWhy::TooBig, follow, window, cx);
    }

    /// Asks about the items copies and moves kept back because the destination can't keep some of
    /// their properties (`properties_ask`), one operation at a time. Called during render, since
    /// the dialog takes focus, and only once no other dialog is open.
    pub(super) fn poll_properties_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_dialog.is_open() || self.properties_ask.is_empty() {
            return;
        }
        let ask = self.properties_ask.remove(0);
        self.ask_drop_properties(ask, window, cx);
    }

    /// Like File Explorer's question about properties that can't be copied: the destination (an
    /// exFAT drive, say) can't keep some of these items' properties, so they were left out.
    /// Asked once for the operation, naming the items like a failure report does; the confirm
    /// button copies or moves them without those properties, Skip leaves them out.
    fn ask_drop_properties(
        &mut self,
        ask: PropertiesAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let names: Vec<String> = ask
            .rerun
            .items
            .iter()
            .map(|item| item_name(&item.source))
            .collect();
        let body = match names.as_slice() {
            [one] => t!("confirm.lossy_one", name = one.as_str()),
            many => t!(
                "confirm.lossy_many",
                count = iris_core::format::format_count(many.len()),
                names = some_names(many)
            ),
        }
        .into_owned();
        let ok = if ask.rerun.is_move() {
            t!("confirm.lossy_move")
        } else {
            t!("confirm.lossy_copy")
        }
        .into_owned();
        self.ask(
            t!("confirm.lossy_title").into_owned(),
            body,
            ok,
            false,
            ConfirmAction::DropProperties(Box::new(ask)),
            window,
            cx,
        );
    }

    /// Ask once before recycling (when "Confirm before deleting" is on).
    pub(super) fn ask_recycle(
        &mut self,
        paths: Vec<PathBuf>,
        follow: OpFollowUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let body = match paths.as_slice() {
            [one] => t!(
                "confirm.recycle_one",
                name = one
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            ),
            many => t!("confirm.recycle_many", count = many.len()),
        }
        .into_owned();
        self.ask(
            t!("confirm.recycle_title").into_owned(),
            body,
            t!("confirm.recycle_ok").into_owned(),
            true,
            ConfirmAction::Op(
                FileOp::Delete {
                    paths,
                    recycle: true,
                },
                follow,
            ),
            window,
            cx,
        );
    }

    /// Extension changed: ask once, like Explorer, since the file may no longer open.
    pub(super) fn ask_extension_change(
        &mut self,
        path: PathBuf,
        new_name: String,
        follow: OpFollowUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask(
            t!("confirm.ext_title").into_owned(),
            t!("confirm.ext_body", name = new_name.as_str()).into_owned(),
            t!("confirm.ext_ok").into_owned(),
            false,
            ConfirmAction::Op(FileOp::Rename { path, new_name }, follow),
            window,
            cx,
        );
    }

    /// Asks about a rename or a new item refused for lack of permission (`admin_ask`, #586): run
    /// it as administrator, or not. Closes the dialog once that has run. Called during render,
    /// since the dialog takes focus, and only once no other dialog is open.
    pub(super) fn poll_admin_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(confirm) = self.confirm_dialog.dialog.as_ref()
            && let ConfirmAction::Elevate(dialog) = &confirm.action
            && dialog.wait == AdminWait::Finished
        {
            self.confirm_dialog.dialog.take();
            window.focus(&self.list_focus, cx);
            cx.notify();
        }
        if self.confirm_dialog.is_open() {
            return;
        }
        let Some(op) = self.admin_ask.take() else {
            return;
        };
        let kind = self.admin_item_kind(&op);
        self.ask(
            super::elevate::sentence(&op),
            String::new(),
            t!("elevate.continue").into_owned(),
            false,
            ConfirmAction::Elevate(Box::new(AdminDialog {
                op,
                kind,
                wait: AdminWait::Asking,
            })),
            window,
            cx,
        );
    }

    /// The kind of the item the dialog asks about, for its icon: as listed here, or else by its
    /// name.
    fn admin_item_kind(&self, op: &FileOp) -> iris_core::filetype::FileKind {
        use iris_core::filetype::{FileKind, file_kind, kind_for_extension};
        let (path, name) = match op {
            FileOp::NewFolder { .. } => return FileKind::Folder,
            FileOp::NewFile { parent, name } => (parent.join(name), name.clone()),
            FileOp::Rename { path, .. } => (path.clone(), item_name(path)),
            FileOp::RenameMany { items } => match items.first() {
                Some((path, _)) => (path.clone(), item_name(path)),
                None => return FileKind::Other,
            },
            FileOp::Copy { .. } | FileOp::Move { .. } | FileOp::Delete { .. } => {
                return FileKind::Other;
            }
        };
        let listed = self
            .model
            .as_ref()
            .filter(|model| path.parent() == Some(model.path.as_path()))
            .and_then(|model| {
                model
                    .index_of(&name)
                    .map(|ix| file_kind(&model.entries[ix]))
            });
        listed.unwrap_or_else(|| {
            let ext = name
                .rsplit_once('.')
                .map_or("", |(_, ext)| ext)
                .to_lowercase();
            kind_for_extension(&ext)
        })
    }

    /// The run the dialog asked for is over: a "no" at the system's prompt (`refused`) brings its
    /// buttons back; anything else closes it (on the next frame, which has the window to give
    /// the keyboard back to the list).
    pub(super) fn admin_dialog_answered(&mut self, refused: bool) {
        if let Some(confirm) = self.confirm_dialog.dialog.as_mut()
            && let ConfirmAction::Elevate(dialog) = &mut confirm.action
            && dialog.wait == AdminWait::Approving
        {
            dialog.wait = if refused {
                AdminWait::Asking
            } else {
                AdminWait::Finished
            };
        }
    }

    /// The dialog asking for administrator permission waits on the system's prompt: its buttons,
    /// Enter and Esc do nothing meanwhile.
    pub(super) fn admin_dialog_waiting(&self) -> bool {
        self.confirm_dialog.dialog.as_ref().is_some_and(
            |c| matches!(&c.action, ConfirmAction::Elevate(d) if d.wait != AdminWait::Asking),
        )
    }

    /// A delete asks about items that don't fit the Recycle Bin: the dialog opens on the next frame
    /// ([`Self::poll_bin_ask`]), after any open before it.
    pub(super) fn handle_bin_ask(&mut self, ask: Box<bin_ask::Ask>, cx: &mut Context<Self>) {
        self.confirm_dialog.bin_asks.push_back(ask);
        // Drawn over this pane only: its tab comes forward, as for the name conflicts.
        cx.emit(super::ExplorerEvent::ConflictAsked);
        cx.notify();
    }

    /// Opens the next question about items that don't fit the Recycle Bin once no other dialog is
    /// open, and closes one whose delete was cancelled meanwhile (in the operation center). It
    /// opens on Cancel: nothing has moved yet, and what it offers can't be undone. Called during
    /// render, since the dialog takes focus.
    pub(super) fn poll_bin_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(confirm) = self.confirm_dialog.dialog.as_ref()
            && let ConfirmAction::Bin(ask) = &confirm.action
            && ask.cancelled()
        {
            self.confirm_cancel(&ConfirmCancel, window, cx);
            return;
        }
        if self.confirm_dialog.is_open() {
            return;
        }
        while let Some(ask) = self.confirm_dialog.bin_asks.pop_front() {
            if ask.cancelled() {
                ask.answer(BinAnswer::Cancel);
                continue;
            }
            let (title, body, ok) = bin_question(&ask.question);
            self.ask(title, body, ok, true, ConfirmAction::Bin(ask), window, cx);
            break;
        }
    }

    /// Closes the question about items that don't fit the Recycle Bin with `answer`, and the delete
    /// waiting for it goes on. Nothing without that question.
    pub(crate) fn answer_bin(
        &mut self,
        answer: BinAnswer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .confirm_dialog
            .dialog
            .as_ref()
            .is_some_and(|confirm| matches!(confirm.action, ConfirmAction::Bin(_)))
            && let Some(confirm) = self.confirm_dialog.dialog.take()
            && let ConfirmAction::Bin(ask) = confirm.action
        {
            ask.answer(answer);
            window.focus(&self.list_focus, cx);
            cx.notify();
        }
    }

    /// Runs the open dialog's action.
    fn confirm_ok(&mut self, _: &ConfirmOk, window: &mut Window, cx: &mut Context<Self>) {
        // Run as administrator: the dialog stays up, waiting on the system's prompt.
        if let Some(confirm) = self.confirm_dialog.dialog.as_mut()
            && let ConfirmAction::Elevate(dialog) = &mut confirm.action
        {
            if dialog.wait == AdminWait::Asking {
                dialog.wait = AdminWait::Approving;
                let op = dialog.op.clone();
                self.run_elevated(op, None, Vec::new(), Vec::new(), cx);
            }
            cx.notify();
            return;
        }
        self.answer_bin(BinAnswer::All, window, cx);
        let Some(confirm) = self.confirm_dialog.dialog.take() else {
            return;
        };
        let focus = confirm
            .bin_focus
            .unwrap_or_else(|| self.look_confirmation_return_focus(cx));
        window.focus(&focus, cx);
        match confirm.action {
            ConfirmAction::DeleteBatchPreset { name, .. } => {
                self.delete_batch_preset(&name, window, cx);
            }
            ConfirmAction::Op(op, follow) => self.run_op(op, follow, cx),
            ConfirmAction::NoBin {
                recycle,
                purge,
                follow,
            } => {
                let (paths, recycle, follow) = if recycle.is_empty() {
                    (purge, false, super::ops::OpFollowUp::purge_part(&follow))
                } else {
                    let follow = follow.recycled(recycle.len(), purge);
                    (recycle, true, follow)
                };
                self.run_op(FileOp::Delete { paths, recycle }, follow, cx);
            }
            ConfirmAction::DropProperties(ask) => self.run_without_properties(*ask, cx),
            // Both answered above.
            ConfirmAction::Elevate(_) | ConfirmAction::Bin(_) => {}
        }
        cx.notify();
    }

    /// Presses `button`.
    fn press_confirm_button(
        &mut self,
        button: ConfirmButton,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match button {
            ConfirmButton::Ok => self.confirm_ok(&ConfirmOk, window, cx),
            ConfirmButton::Cancel => self.confirm_cancel(&ConfirmCancel, window, cx),
            ConfirmButton::Between => self.answer_bin(BinAnswer::Fitting, window, cx),
        }
    }

    /// Space and Enter press the button the keyboard is on, never one it isn't on (#564): Enter on
    /// the press, like a default button, Space on the release, like a button in Windows. Taken
    /// before the button sees the key (the capture phase), so the button doesn't press itself
    /// too, and kept from the list behind (Quick Look). Another key lets a held Space go.
    fn confirm_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(confirm) = self.confirm_dialog.dialog.as_mut() else {
            return;
        };
        let plain = !event.keystroke.modifiers.modified();
        match event.keystroke.key.as_str() {
            "space" if plain => {
                cx.stop_propagation();
                // The button shows pressed while the key is down (a held key repeats: once).
                if confirm.space_down.is_none()
                    && let Some(button) = confirm.keyboard_on(window)
                {
                    confirm.space_down = Some(button);
                    cx.notify();
                }
            }
            "enter" if plain => {
                if let Some(button) = confirm.keyboard_on(window) {
                    cx.stop_propagation();
                    self.press_confirm_button(button, window, cx);
                }
            }
            _ => {
                if confirm.space_down.take().is_some() {
                    cx.notify();
                }
            }
        }
    }

    /// Lets a held Space go without pressing anything.
    fn let_space_go(&mut self, cx: &mut Context<Self>) {
        if let Some(confirm) = self.confirm_dialog.dialog.as_mut()
            && confirm.space_down.take().is_some()
        {
            cx.notify();
        }
    }

    /// Whether a button of the dialog is drawn pressed: Space is held down on it. Kept for tests:
    /// the pressed look is only a fill, which isn't in what a screen reader reads.
    #[cfg(test)]
    pub(crate) fn confirm_pressed_for_test(&self) -> bool {
        self.confirm_dialog
            .dialog
            .as_ref()
            .is_some_and(|c| c.space_down.is_some())
    }

    /// The release of a Space that went down in the dialog presses the button it went down on,
    /// if the keyboard is still there. A release alone presses nothing.
    fn confirm_key_up(
        &mut self,
        event: &gpui::KeyUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key != "space" {
            return;
        }
        let Some(confirm) = self.confirm_dialog.dialog.as_mut() else {
            return;
        };
        let Some(pressed) = confirm.space_down.take() else {
            return;
        };
        cx.stop_propagation();
        if confirm.keyboard_on(window) == Some(pressed) {
            self.press_confirm_button(pressed, window, cx);
        } else {
            cx.notify();
        }
    }

    /// Cancel (Esc, the button, clicking outside): the dialog fades out. Confirming closes it at
    /// once, since the operation starts right away. Items kept back for properties the
    /// destination can't keep are skipped, and reported as such.
    fn confirm_cancel(&mut self, _: &ConfirmCancel, window: &mut Window, cx: &mut Context<Self>) {
        if self.admin_dialog_waiting() {
            return;
        }
        if let Some(mut confirm) = self.confirm_dialog.dialog.take() {
            #[cfg(feature = "plugins")]
            if let ConfirmAction::Op(_, follow) = &confirm.action {
                follow.cancel_plugin(cx);
            }
            let return_focus = match &confirm.action {
                ConfirmAction::DeleteBatchPreset { return_focus, .. } => return_focus.clone(),
                _ => confirm
                    .bin_focus
                    .clone()
                    .unwrap_or_else(|| self.look_confirmation_return_focus(cx)),
            };
            let skipped = match &mut confirm.action {
                ConfirmAction::DropProperties(ask) => Some(std::mem::take(&mut ask.failed)),
                ConfirmAction::Bin(ask) => {
                    ask.answer(BinAnswer::Cancel);
                    None
                }
                ConfirmAction::DeleteBatchPreset { .. }
                | ConfirmAction::Op(..)
                | ConfirmAction::NoBin { .. }
                | ConfirmAction::Elevate(_) => None,
            };
            crate::components::DialogSlot::fade_out(
                self,
                |this| &mut this.confirm_dialog.dialog,
                confirm,
                cx,
            );
            window.focus(&return_focus, cx);
            if let Some(failed) = skipped {
                self.skip_without_properties(&failed, cx);
            }
            cx.notify();
        }
    }

    /// Whether a confirmation is open (tests).
    #[cfg(test)]
    pub(crate) fn confirm_title(&self) -> Option<String> {
        self.confirm_dialog
            .dialog
            .as_ref()
            .map(|c| c.title.to_string())
    }

    /// The open confirmation's text (tests).
    #[cfg(test)]
    pub(crate) fn confirm_body(&self) -> Option<String> {
        self.confirm_dialog
            .dialog
            .as_ref()
            .map(|c| c.body.to_string())
    }

    /// The open confirmation's confirm button (tests).
    #[cfg(test)]
    pub(crate) fn confirm_ok_label(&self) -> Option<String> {
        self.confirm_dialog
            .dialog
            .as_ref()
            .map(|c| c.ok.to_string())
    }

    pub(super) fn render_confirm(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let viewport = window.viewport_size();
        let mut priority = 2;
        let dialog = self.confirm_dialog.dialog.render(|confirm, _| {
            if matches!(confirm.action, ConfirmAction::DeleteBatchPreset { .. }) {
                priority = 4;
            }
            Some(Self::confirm_dialog(confirm, viewport, cx))
        })?;
        Some(
            deferred(anchored().position(point(px(0.), px(0.))).child(dialog))
                .with_priority(priority)
                .into_any_element(),
        )
    }

    /// The content and actions for the confirmation.
    fn confirm_dialog(
        confirm: &Confirm,
        viewport: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> crate::components::Dialog {
        use crate::components::{Button, Dialog, DialogButtons};
        // Space is held on a button: it shows pressed, as under the mouse.
        let pressed = if confirm.danger {
            theme::danger_pressed()
        } else {
            theme::accent_pressed()
        };
        // The veil covers the whole window (sidebar, tabs and title bar too) and, while the
        // dialog is open, takes every press, hover and wheel turn, so nothing behind it can be
        // clicked or changed (#368). Fading out, it lets them through like Quick Look's.
        // Run as administrator (#586): the item it is about instead of a message, and while the
        // system's prompt is up a line saying so, with the buttons waiting. Only its buttons or
        // Esc close it.
        let admin = match &confirm.action {
            ConfirmAction::Elevate(dialog) => Some(dialog.as_ref()),
            _ => None,
        };
        let waiting = admin.is_some_and(|d| d.wait != AdminWait::Asking);
        // Items that don't fit the Recycle Bin (#1132): the first few by name, and a third answer
        // where some items do fit.
        let bin = match &confirm.action {
            ConfirmAction::Bin(ask) => Some(ask.as_ref()),
            _ => None,
        };
        let some_fit = bin.is_some_and(|ask| ask.question.fitting() > 0);
        Dialog::new("confirm", confirm.title.clone())
            .children(bin.filter(|ask| !ask.named.is_empty()).map(bin_items))
            .alert(true)
            .when(admin.is_none(), |d| d.message(confirm.body.clone()))
            .children(admin.map(|dialog| admin_item(&dialog.op, dialog.kind, waiting)))
            .viewport(viewport)
            .key_context(CONTEXT)
            .focus_scope(&confirm.focus)
            .on_action(cx.listener(Self::confirm_ok))
            .on_action(cx.listener(|this, _: &ConfirmYes, w, cx| {
                if !this.confirm_dialog.dialog.as_ref().is_some_and(|c| matches!(c.action, ConfirmAction::Bin(_))) {
                    this.confirm_ok(&ConfirmOk,w,cx);
                }
            }))
            .on_action(cx.listener(Self::confirm_cancel))
            // A key bound to moving the focus reaches the dialog as its action, not as a
            // key: it lets a held Space go too, and the focus still moves.
            .capture_action(cx.listener(|this, _: &DialogNext, _, cx| {
                this.let_space_go(cx);
            }))
            .capture_action(cx.listener(|this, _: &DialogPrev, _, cx| {
                this.let_space_go(cx);
            }))
            .capture_key_down(cx.listener(Self::confirm_key_down))
            .capture_key_up(cx.listener(Self::confirm_key_up))
            .when(admin.is_none(), |d| {
                d.on_dismiss(cx.listener(
                    |this, _: &gpui::MouseDownEvent, window, cx| {
                        this.confirm_cancel(&ConfirmCancel, window, cx);
                    },
                ))
            })
            .buttons(
                DialogButtons::new(
                    Button::new("confirm-cancel", confirm.action.cancel_label())
                        .disabled(waiting)
                        .track_focus(&confirm.cancel_focus)
                        .when(confirm.space_down == Some(ConfirmButton::Cancel), |b| {
                            b.bg(theme::wash_strong())
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.confirm_cancel(&ConfirmCancel, window, cx);
                        })),
                    Button::new("confirm-ok", confirm.ok.clone())
                        .when(admin.is_some(), Button::uac_shield)
                        .disabled(waiting)
                        .track_focus(&confirm.ok_focus)
                        .when(confirm.space_down == Some(ConfirmButton::Ok), |b| {
                            b.bg(pressed)
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.confirm_ok(&ConfirmOk, window, cx);
                        })),
                )
                    .when(some_fit, |buttons| {
                        buttons.between(
                            Button::new("confirm-between", t!("confirm.bin_fitting").into_owned())
                                .track_focus(&confirm.between_focus)
                                .when(confirm.space_down==Some(ConfirmButton::Between), |b| {
                                    b.bg(theme::wash_strong())
                                })
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.answer_bin(BinAnswer::Fitting, window, cx);
                                })),
                        )
                    })
                    .danger(confirm.danger)
                    .default_cancel(matches!(confirm.action,ConfirmAction::Bin(_))),
            )
    }
}

/// The item the dialog asking for administrator permission is about: its icon, its name and,
/// fainter, the folder it is in; then, while the system's prompt is up, a line saying so.
pub(crate) fn admin_item(
    op: &FileOp,
    kind: iris_core::filetype::FileKind,
    waiting: bool,
) -> gpui::AnyElement {
    let name = super::elevate::first_name(op);
    let parent = match op {
        FileOp::Rename { path, .. } => path.parent().map(std::path::Path::to_path_buf),
        FileOp::RenameMany { items } => items.first().and_then(|(p, _)| p.parent().map(Into::into)),
        FileOp::NewFolder { parent, .. } | FileOp::NewFile { parent, .. } => Some(parent.clone()),
        FileOp::Copy { .. } | FileOp::Move { .. } | FileOp::Delete { .. } => None,
    };
    gpui::div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(theme::s_12())
        .child(
            gpui::div()
                .debug_selector(|| "confirm-admin-item".to_owned())
                .flex()
                .items_center()
                .gap(theme::s_12())
                .child(super::kind_icon(kind, theme::icon_lg()))
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(theme::s_2())
                        .child(
                            gpui::div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_middle()
                                .child(name),
                        )
                        .children(parent.map(|parent| {
                            gpui::div()
                                .text_size(theme::fs_12())
                                .text_color(theme::text_muted())
                                .overflow_hidden()
                                .whitespace_nowrap()
                                // A long path keeps its end, the folder the item is in.
                                .text_ellipsis_start()
                                .child(parent.display().to_string())
                        })),
                ),
        )
        .when(waiting, |d| {
            d.child(
                gpui::div()
                    .debug_selector(|| "confirm-admin-waiting".to_owned())
                    .text_color(theme::text_muted())
                    .child(t!("search.service_busy").into_owned()),
            )
        })
        .into_any_element()
}

/// The first few items that don't fit the Recycle Bin, each with its icon, and how many more there
/// are. A long name loses its middle and keeps its extension.
fn bin_items(ask: &bin_ask::Ask) -> gpui::Div {
    let more = ask.question.over.len().saturating_sub(ask.named.len());
    gpui::div()
        .debug_selector(|| "confirm-bin-items".to_owned())
        .flex_none()
        .flex()
        .flex_col()
        .gap(theme::s_8())
        .px(theme::s_12())
        .py(theme::s_12())
        .rounded(theme::r_8())
        .border_1()
        .border_color(theme::line())
        .bg(theme::wash())
        .children(ask.named.iter().enumerate().map(|(ix, (path, entry))| {
            let kind = entry.as_ref().map_or_else(
                || {
                    iris_core::filetype::kind_for_extension(
                        path.extension()
                            .and_then(|x| x.to_str())
                            .unwrap_or_default(),
                    )
                },
                iris_core::filetype::file_kind,
            );
            let icon = super::kind_icon(kind, theme::icon());
            let size = entry
                .as_ref()
                .filter(|entry| !entry.is_dir_like())
                .map(|entry| iris_core::format::format_size(entry.size));
            gpui::div()
                .debug_selector(move || format!("confirm-bin-item-{ix}"))
                .flex()
                .items_center()
                .gap(theme::s_8())
                .child(icon)
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .child(item_name(path)),
                )
                .children(size.map(|size| {
                    gpui::div()
                        .debug_selector(move || format!("confirm-bin-size-{ix}"))
                        .flex_none()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        .child(size)
                }))
        }))
        .when(more > 0, |d| {
            d.child(
                gpui::div()
                    .debug_selector(|| "confirm-bin-more".to_owned())
                    // Under the names, past their icons.
                    .pl(theme::icon() + theme::s_8())
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(
                        t!(
                            "preview.more_items",
                            count = iris_core::format::format_count(more)
                        )
                        .into_owned(),
                    ),
            )
        })
}

/// The title and the text of the question about items that don't fit the Recycle Bin, and what its
/// button that deletes says: how many of how many don't fit and where the others go, or that none
/// does. One item alone is named, as when it is kept back later ([`no_bin_text`]).
fn bin_question(question: &BinQuestion) -> (String, String, String) {
    use iris_core::format::format_count;
    let fitting = question.fitting();
    if fitting > 0 {
        let mut body = tn!(
            "confirm.bin_some",
            question.over.len(),
            total = format_count(question.total)
        )
        .into_owned();
        body.push_str(&t!("confirm.gap"));
        body.push_str(&tn!("confirm.no_bin_others", fitting));
        return (
            t!("confirm.bin_some_title").into_owned(),
            body,
            t!("confirm.bin_all").into_owned(),
        );
    }
    let body = if question.total > 1 {
        t!("confirm.bin_none", count = format_count(question.total)).into_owned()
    } else {
        no_bin_text(NoBinWhy::TooBig, &question.over, 0)
    };
    (
        t!("recycle.confirm_purge_title").into_owned(),
        body,
        t!("recycle.purge").into_owned(),
    )
}

/// Whether a rename changes the extension (folders and case-only changes don't count).
pub(crate) fn extension_changed(old: &str, new: &str) -> bool {
    let ext = |name: &str| {
        name.rfind('.')
            .filter(|&dot| dot > 0)
            .map(|dot| name[dot + 1..].to_lowercase())
    };
    ext(old) != ext(new)
}

/// What the question about deleting `purge` permanently instead says: why, and that `recycled`
/// other items go to the Recycle Bin, if there are any.
fn no_bin_text(why: NoBinWhy, purge: &[PathBuf], recycled: usize) -> String {
    let count = iris_core::format::format_count(purge.len());
    let mut body = match (why, purge) {
        (NoBinWhy::NoBin, [one]) => t!("confirm.no_bin_one", name = item_name(one)),
        (NoBinWhy::NoBin, _) => t!("confirm.no_bin_many", count = count),
        (NoBinWhy::TooBig, [one]) => t!("confirm.too_big_one", name = item_name(one)),
        (NoBinWhy::TooBig, _) => t!("confirm.too_big_many", count = count),
    }
    .into_owned();
    if recycled > 0 {
        body.push_str(&t!("confirm.gap"));
        body.push_str(&tn!("confirm.no_bin_others", recycled));
    }
    body
}

/// An item's name for a message: its file name, else the whole path.
pub(super) fn item_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// The first few of `names` for a message, then "and N more".
pub(super) fn some_names(names: &[String]) -> String {
    const NAMES: usize = 3;
    let mut shown = names
        .iter()
        .take(NAMES)
        .cloned()
        .collect::<Vec<_>>()
        .join(&t!("ops.list_separator"));
    if names.len() > NAMES {
        shown.push_str(&t!("fail.more_items", count = names.len() - NAMES));
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::extension_changed;

    #[test]
    fn detects_extension_changes() {
        assert!(extension_changed("report.docx", "report.pdf"));
        assert!(extension_changed("report.docx", "report"));
        assert!(extension_changed("notes", "notes.txt"));
        assert!(!extension_changed("report.docx", "new report.docx"));
        assert!(!extension_changed("a.TXT", "b.txt"), "case doesn't count");
        assert!(
            !extension_changed(".gitignore", ".env"),
            "a leading dot is not an extension"
        );
    }
}
