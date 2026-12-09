//! A dialog over the window: the veil that keeps the rest from being used, and the panel with its
//! title, message, content and buttons.

use gpui::{
    AnimationExt as _, AnyElement, App, ElementId, FocusHandle, Interactivity, KeyBinding,
    MouseButton, MouseDownEvent, Pixels, Role, SharedString, Size, Stateful, StyleRefinement,
    Window, actions, div, prelude::*, svg,
};

use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::motion;
use crate::theme::{self, UiFont as _};

actions!(
    dialog,
    [
        /// Moves the keyboard to the dialog's next control, staying in the dialog.
        DialogNext,
        /// Moves the keyboard to the dialog's previous control, staying in the dialog.
        DialogPrev,
        /// Dismisses the current standard dialog.
        DialogCancel
    ]
);

/// The veil's key context: Tab and Shift+Tab stay in the dialog under it.
const CONTEXT: &str = "ArkeDialog";
const CANCELLABLE_CONTEXT: &str = "ArkeCancellableDialog";

/// The key context of a dialog's button bar ([`super::DialogButtons`]); a row of other buttons in
/// a dialog wears it too, so Enter presses the one with the keyboard there.
pub const BUTTONS_CONTEXT: &str = "ArkeDialogButtons";

/// Tab and Shift+Tab inside a dialog: from control to control, round inside the dialog (#322).
/// Enter on one of its buttons presses that button: the dialog's own Enter (its default button)
/// and anything bound to Enter behind it are left out there.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", DialogNext, Some(CONTEXT)),
        KeyBinding::new("shift-tab", DialogPrev, Some(CONTEXT)),
        KeyBinding::new("escape", DialogCancel, Some(CANCELLABLE_CONTEXT)),
        KeyBinding::new("enter", gpui::NoAction {}, Some(BUTTONS_CONTEXT)),
    ]);
}

/// How wide a [`Dialog`] is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DialogWidth {
    /// [`theme::dialog_w`]: a dialog that asks a question or for one thing (a confirmation, a
    /// password).
    #[default]
    Message,
    /// [`theme::dialog_w_wide`]: a dialog with a form or a list.
    Form,
}

/// What a press on the veil runs (cancelling the dialog).
type DismissHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;
type CancelHandler = std::rc::Rc<dyn Fn(&mut Window, &mut App) + 'static>;

/// Owns a standard dialog's open and dismissed states. Open with `show`, draw with
/// `render`, and use `dismiss` for cancellation or `take` to run an accepted action.
/// Only the open value participates in focus and actions.
pub struct DialogSlot<T> {
    open: Option<T>,
    leaving: Option<motion::Leaving<T>>,
    appearance: u64,
}

impl<T> Default for DialogSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> DialogSlot<T> {
    /// An empty dialog slot.
    pub const fn new() -> Self {
        Self {
            open: None,
            leaving: None,
            appearance: 0,
        }
    }

    /// Open a dialog and discard any previous dismissal.
    pub fn show(&mut self, value: T) {
        self.leaving = None;
        self.open = Some(value);
        self.appearance = self.appearance.wrapping_add(1);
    }

    /// Whether a dialog currently handles input.
    pub const fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Whether a dismissed dialog is still being drawn.
    pub fn is_dismissing(&self) -> bool {
        motion::enabled() && self.leaving.is_some()
    }

    /// The live value.
    pub const fn as_ref(&self) -> Option<&T> {
        self.open.as_ref()
    }

    /// The live value, for form edits or asynchronous results.
    pub fn as_mut(&mut self) -> Option<&mut T> {
        self.open.as_mut()
    }

    /// Close immediately and return the input for the action the user accepted.
    pub fn take(&mut self) -> Option<T> {
        self.open.take()
    }
}

impl<T: 'static> DialogSlot<T> {
    /// Close immediately for input, retaining the display until its exit animation finishes.
    /// Returns whether there was an open dialog.
    pub fn dismiss<V: 'static>(
        owner: &mut V,
        slot: fn(&mut V) -> &mut Self,
        restore_focus: Option<(&FocusHandle, &mut Window)>,
        cx: &mut gpui::Context<V>,
    ) -> bool {
        let Some(value) = slot(owner).take() else {
            return false;
        };
        Self::fade_out(owner, slot, value, cx);
        if let Some((focus, window)) = restore_focus {
            window.focus(focus, cx);
        }
        true
    }

    /// Retain a value taken for cancellation when the caller also needs it for cleanup.
    pub fn fade_out<V: 'static>(
        owner: &mut V,
        slot: fn(&mut V) -> &mut Self,
        value: T,
        cx: &mut gpui::Context<V>,
    ) {
        if motion::enabled() {
            motion::Leaving::start(owner, value, move |view| &mut slot(view).leaving, cx);
        } else {
            cx.notify();
        }
    }

    /// Draw the dialog, passing whether it is fading out to builders with editable fields.
    pub fn render(&self, build: impl FnOnce(&T, bool) -> Option<Dialog>) -> Option<Dialog> {
        if let Some(open) = &self.open {
            return build(open, false).map(|mut dialog| {
                dialog.appear_id = ElementId::NamedInteger("dialog-appear".into(), self.appearance);
                dialog
            });
        }
        let leaving = self.leaving.as_ref().filter(|_| motion::enabled())?;
        build(&leaving.value, true).map(|dialog| dialog.leaving(Some(leaving.id("dialog-leave"))))
    }
}

/// A dialog: a veil over the whole window (or what the caller places it in) that takes every
/// press, and centered on it the panel: the title, a muted message, the content given with
/// `.child(...)`, and its buttons ([`super::DialogButtons`], whose buttons are Tab stops) at the
/// bottom. It fades in with its veil over [`motion::BASE`], without moving, and a dismissed one
/// ([`Self::leaving`]) fades out over [`motion::EXIT`].
///
/// The panel is the caller's for its keys: `.key_context(...)`, `.on_action(...)`,
/// `.track_focus(...)` and the other handlers go on the panel, and `.w(...)` and other styles
/// refine it. With [`Self::focus_scope`] Tab and Shift+Tab go round its controls (call
/// [`bind_keys`] once). Screen readers read it as a dialog (an alert dialog with
/// [`Self::alert`]) named by its title and described by its message.
#[derive(IntoElement)]
#[must_use]
pub struct Dialog {
    title: SharedString,
    alert: bool,
    message: Option<SharedString>,
    width: DialogWidth,
    scope: Option<FocusHandle>,
    panel: Stateful<gpui::Div>,
    children: Vec<AnyElement>,
    buttons: Option<AnyElement>,
    on_dismiss: Option<DismissHandler>,
    on_cancel: Option<CancelHandler>,
    viewport: Option<Size<Pixels>>,
    panel_slide: Pixels,
    leaving: Option<ElementId>,
    appear: bool,
    appear_id: ElementId,
    veil_id: ElementId,
}

impl Dialog {
    /// A dialog titled `title`. `id` is the panel's element id; the veil's is `"{id}-veil"`.
    pub fn new(id: &str, title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            alert: false,
            message: None,
            width: DialogWidth::default(),
            scope: None,
            panel: div().id(SharedString::from(id.to_owned())),
            children: Vec::new(),
            buttons: None,
            on_dismiss: None,
            on_cancel: None,
            viewport: None,
            panel_slide: Pixels::ZERO,
            leaving: None,
            appear: true,
            appear_id: "dialog-appear".into(),
            veil_id: SharedString::from(format!("{id}-veil")).into(),
        }
    }

    /// It asks before something that can't be undone: read as an alert dialog.
    pub fn alert(mut self, alert: bool) -> Self {
        self.alert = alert;
        self
    }

    /// The muted line under the title, which says what it asks; also its description for
    /// screen readers.
    pub fn message(mut self, message: impl Into<SharedString>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// How wide it is (a message's width by default).
    pub fn width(mut self, width: DialogWidth) -> Self {
        self.width = width;
        self
    }

    /// The focus the dialog keeps the keyboard in: the panel tracks it, and Tab and Shift+Tab go
    /// round the controls inside it.
    pub fn focus_scope(mut self, focus: &FocusHandle) -> Self {
        self.scope = Some(focus.clone());
        self.track_focus(focus)
    }

    /// Its buttons, at the bottom: a [`super::DialogButtons`].
    pub fn buttons(mut self, buttons: impl IntoElement) -> Self {
        self.buttons = Some(buttons.into_any_element());
        self
    }

    /// What a press on the veil, outside the panel, runs (usually what Cancel does). Without it,
    /// a press there does nothing (choices made in the dialog are worth keeping).
    pub fn on_dismiss(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_dismiss = Some(Box::new(handler));
        self
    }

    /// Use one cancellation callback for Escape and a click on the veil.
    /// Use `DialogSlot::dismiss` in the callback to play the exit animation.
    pub fn on_cancel(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_cancel = Some(std::rc::Rc::new(handler));
        self
    }

    /// The veil's size, for a dialog drawn at the window's corner (`anchored`) rather than over
    /// a parent it fills.
    pub fn viewport(mut self, size: Size<Pixels>) -> Self {
        self.viewport = Some(size);
        self
    }

    /// Move the panel vertically as the veil fades. The veil stays in place.
    pub fn panel_slide(mut self, offset: Pixels) -> Self {
        self.panel_slide = offset;
        self
    }

    /// The dialog was dismissed and is fading out (a [`motion::Leaving`] ghost, `id` its
    /// animation id): its veil lets presses through, and nothing in it can be used.
    pub fn leaving(mut self, id: Option<ElementId>) -> Self {
        self.leaving = id;
        self
    }

    /// Whether it fades in (on by default): off when it comes back at once, so it reads as the
    /// same dialog staying open (a wrong password asked again).
    pub fn appear(mut self, appear: bool) -> Self {
        self.appear = appear;
        self
    }
}

impl InteractiveElement for Dialog {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.panel.interactivity()
    }
}

impl StatefulInteractiveElement for Dialog {}

impl Styled for Dialog {
    fn style(&mut self) -> &mut StyleRefinement {
        self.panel.style()
    }
}

impl ParentElement for Dialog {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for Dialog {
    #[expect(
        clippy::too_many_lines,
        reason = "keeps dialog layout, focus, and interaction together"
    )]
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let Self {
            title,
            alert,
            message,
            width,
            scope,
            mut panel,
            children,
            buttons,
            on_dismiss,
            on_cancel,
            viewport,
            panel_slide,
            leaving,
            appear,
            appear_id,
            veil_id,
        } = self;
        let out = leaving.is_some();
        if out && !motion::enabled() {
            return div().into_any_element();
        }
        // The caller's styles refine the panel's own.
        let refine = std::mem::take(panel.style());
        let mut panel = panel
            .a11y(
                if alert { Role::AlertDialog } else { Role::Dialog },
                title.clone(),
            )
            .when_some(message.clone(), gpui::StatefulInteractiveElement::aria_description)
            .when_some(scope, |d, scope| {
                let back = scope.clone();
                d.on_action(move |_: &DialogNext, window, cx| {
                    crate::keynav::next_within(&scope, window, cx);
                })
                .on_action(move |_: &DialogPrev, window, cx| {
                    crate::keynav::prev_within(&back, window, cx);
                })
            })
            // A press on the panel isn't one on the veil.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(match width {
                DialogWidth::Message => theme::dialog_w(),
                DialogWidth::Form => theme::dialog_w_wide(),
            })
            .max_w_full()
            .p(theme::dialog_pad())
            .flex()
            .flex_col()
            .gap(theme::dialog_gap())
            .rounded(theme::r_12())
            .bg(theme::overlay())
            .shadow(theme::elev_3())
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .child(theme::type_dialog_title(div().flex_none()).child(title))
            .children(message.map(|message| {
                div()
                    .flex_none()
                    .text_color(theme::text_muted())
                    .child(message)
            }))
            .children(children)
            .children(buttons);
        panel.style().refine(&refine);
        let panel = if panel_slide == Pixels::ZERO || !motion::enabled() {
            panel.into_any_element()
        } else if let Some(id) = &leaving {
            panel
                .with_animation(
                    (id.clone(), "panel-slide"),
                    motion::exit(),
                    move |panel, t| panel.top(panel_slide * motion::ease_in(t)),
                )
                .into_any_element()
        } else if appear {
            panel
                .with_animation(
                    (appear_id.clone(), "panel-slide"),
                    motion::enter(),
                    move |panel, t| panel.top(panel_slide * (1. - t)),
                )
                .into_any_element()
        } else {
            panel.into_any_element()
        };
        let press_veil = on_dismiss.or_else(|| {
            on_cancel.clone().map(|cancel| {
                Box::new(
                    move |_: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                        cancel(window, cx);
                    },
                ) as DismissHandler
            })
        });
        let veil = div()
            .id(veil_id)
            .key_context(CONTEXT)
            .map(|d| match viewport {
                Some(size) => d.w(size.width).h(size.height),
                None => d.absolute().inset_0(),
            })
            .p(theme::s_16())
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::veil())
            .map(|d| {
                if out {
                    // Fading out, it lets presses through to what is under it, and its controls
                    // can't be used.
                    d.child(motion::inert(panel))
                } else {
                    // Open, it takes every press, hover and wheel turn, so nothing behind it can
                    // be clicked or changed.
                    d.occlude()
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .when_some(press_veil, |d, dismiss| {
                            d.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                                dismiss(event, window, cx);
                            })
                        })
                        .when_some(on_cancel, |d, cancel| {
                            d.key_context("ArkeDialog ArkeCancellableDialog").on_action(
                                move |_: &DialogCancel, window, cx| {
                                    cancel(window, cx);
                                    cx.stop_propagation();
                                },
                            )
                        })
                        .child(
                            div()
                                .id("modal-window-drag")
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .h(theme::s_24())
                                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                    window.start_window_move();
                                    cx.stop_propagation();
                                }),
                        )
                        .child(panel)
                }
            });
        if !motion::enabled() {
            return veil.into_any_element();
        }
        match leaving {
            Some(id) => veil
                .with_animation(id, motion::exit(), |el, t| motion::slide_out(el, t, 0., 0.))
                .into_any_element(),
            None if appear => veil
                .with_animation(appear_id, motion::enter(), |el, t| {
                    motion::slide_in(el, t, 0., 0.)
                })
                .into_any_element(),
            None => veil.into_any_element(),
        }
    }
}

/// A line saying what went wrong (a wrong password, a connection that failed): 12 px in the
/// danger color, after an icon in it. Danger text never stands alone: the icon says it is a
/// warning to anyone who doesn't tell the color apart.
pub fn error_line(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .flex()
        .items_start()
        .gap(theme::s_6())
        .text_size(theme::fs_12())
        .text_color(theme::danger())
        .child(
            svg()
                .path(Icon::Info.path())
                .flex_none()
                // Centered on the first line of the text beside it.
                .mt(theme::s_4())
                .size(theme::icon_sm())
                .text_color(theme::danger()),
        )
        .child(div().min_w_0().child(text.into()))
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::components::testing::{Count, aria, click, open, redraw};
    use crate::components::{Button, DialogButtons};

    /// A confirmation as the file list asks one: Cancel and Delete, a press outside cancels.
    fn ask(
        cancels: &Count,
        oks: &Count,
        focus: Option<FocusHandle>,
    ) -> impl Fn() -> AnyElement + 'static {
        let (cancels, oks) = (cancels.clone(), oks.clone());
        move || {
            let (cancel, ok, outside) = (cancels.clone(), oks.clone(), cancels.clone());
            Dialog::new("ask", "Delete permanently?")
                .alert(true)
                .message("a.txt will be deleted. This can't be undone.")
                .map(|d| match &focus {
                    Some(focus) => d.focus_scope(focus),
                    None => d,
                })
                .on_dismiss(move |_, _, _| outside.hit())
                .buttons(
                    DialogButtons::new(
                        Button::new("ask-cancel", "Cancel").on_click(move |_, _, _| cancel.hit()),
                        Button::new("ask-ok", "Delete").on_click(move |_, _, _| ok.hit()),
                    )
                    .danger(true),
                )
                .into_any_element()
        }
    }

    #[gpui::test]
    fn the_buttons_answer_and_a_press_outside_cancels(cx: &mut TestAppContext) {
        let (cancels, oks) = (Count::default(), Count::default());
        let cx = open(cx, ask(&cancels, &oks, None));
        click(cx, "ask-ok");
        assert_eq!((cancels.get(), oks.get()), (0, 1));
        // The left edge below the window drag strip is on the veil.
        cx.simulate_click(
            gpui::point(gpui::px(2.), gpui::px(48.)),
            gpui::Modifiers::none(),
        );
        redraw(cx);
        assert_eq!((cancels.get(), oks.get()), (1, 1));
    }

    #[gpui::test]
    fn one_callback_handles_escape_and_a_press_on_the_veil(cx: &mut TestAppContext) {
        cx.update(bind_keys);
        let focus = cx.update(|cx| cx.focus_handle());
        let cancels = Count::default();
        let cx = open(cx, {
            let (focus, cancels) = (focus.clone(), cancels.clone());
            move || {
                let cancels = cancels.clone();
                Dialog::new("ask", "Cancel this dialog?")
                    .focus_scope(&focus)
                    .on_cancel(move |_, _| cancels.hit())
                    .into_any_element()
            }
        });
        cx.update(|window, cx| window.focus(&focus, cx));
        redraw(cx);
        cx.simulate_keystrokes("escape");
        assert_eq!(cancels.get(), 1);
        cx.simulate_click(
            gpui::point(gpui::px(2.), gpui::px(48.)),
            gpui::Modifiers::none(),
        );
        assert_eq!(cancels.get(), 2);
    }

    #[gpui::test]
    fn screen_readers_read_an_alert_with_its_message(cx: &mut TestAppContext) {
        let (cancels, oks) = (Count::default(), Count::default());
        let cx = open(cx, ask(&cancels, &oks, None));
        let aria = aria(cx, "Delete permanently?");
        assert!(aria.contains("\"role\": \"AlertDialog\""), "{aria}");
        assert!(aria.contains("can't be undone"), "{aria}");
    }

    /// Tab goes from button to button and round, and Space presses the one it is on.
    #[gpui::test]
    fn tab_goes_round_the_buttons(cx: &mut TestAppContext) {
        let (cancels, oks) = (Count::default(), Count::default());
        cx.update(bind_keys);
        let focus = cx.update(|cx| cx.focus_handle());
        let cx: &mut VisualTestContext = open(cx, ask(&cancels, &oks, Some(focus.clone())));
        cx.update(|window, cx| window.focus(&focus, cx));
        redraw(cx);
        let press = |cx: &mut VisualTestContext| {
            cx.simulate_keystrokes("space");
            let keystroke = gpui::Keystroke::parse("space").unwrap();
            cx.update(|window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                    cx,
                );
            });
            redraw(cx);
        };
        cx.simulate_keystrokes("tab");
        redraw(cx);
        press(cx);
        assert_eq!((cancels.get(), oks.get()), (1, 0), "Tab lands on Cancel");
        cx.simulate_keystrokes("tab");
        redraw(cx);
        press(cx);
        assert_eq!((cancels.get(), oks.get()), (1, 1), "then on Delete");
        cx.simulate_keystrokes("tab");
        redraw(cx);
        press(cx);
        assert_eq!((cancels.get(), oks.get()), (2, 1), "and round to Cancel");
    }

    gpui::actions!(dialog_test, [Confirm]);

    /// Enter on a focused Cancel cancels: the dialog's own Enter, its default button, is left
    /// out while one of its buttons has the keyboard.
    #[gpui::test]
    fn enter_presses_the_focused_button(cx: &mut TestAppContext) {
        let (cancels, oks) = (Count::default(), Count::default());
        cx.update(|cx| {
            bind_keys(cx);
            cx.bind_keys([KeyBinding::new("enter", Confirm, Some("Asking"))]);
        });
        let focus = cx.update(|cx| cx.focus_handle());
        let cx: &mut VisualTestContext = open(cx, {
            let (cancels, oks, focus) = (cancels.clone(), oks.clone(), focus.clone());
            move || {
                let (cancel, ok, enter) = (cancels.clone(), oks.clone(), oks.clone());
                Dialog::new("ask", "Delete permanently?")
                    .key_context("Asking")
                    .on_action(move |_: &Confirm, _, _| enter.hit())
                    .focus_scope(&focus)
                    .buttons(DialogButtons::new(
                        Button::new("ask-cancel", "Cancel").on_click(move |_, _, _| cancel.hit()),
                        Button::new("ask-ok", "Delete").on_click(move |_, _, _| ok.hit()),
                    ))
                    .into_any_element()
            }
        });
        cx.update(|window, cx| window.focus(&focus, cx));
        redraw(cx);
        cx.simulate_keystrokes("enter");
        redraw(cx);
        assert_eq!(
            (cancels.get(), oks.get()),
            (0, 1),
            "Enter on the dialog confirms"
        );
        cx.simulate_keystrokes("tab enter");
        let keystroke = gpui::Keystroke::parse("enter").unwrap();
        cx.update(|window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                cx,
            );
        });
        redraw(cx);
        assert_eq!(
            (cancels.get(), oks.get()),
            (1, 1),
            "Enter on Cancel cancels"
        );
    }
}
