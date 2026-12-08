use gpui::{
    Anchor, AnyElement, App, Entity, IntoElement, KeyDownEvent, MouseButton, RenderOnce,
    ScrollHandle, SharedString, Window, anchored, deferred, div, point, prelude::*, px, svg,
};
use serde_json::Value;

use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::keynav::KeyStop as _;
use crate::theme;

use super::{super::manifest::Choice, form::Destination};

#[derive(IntoElement)]
pub(super) struct Control {
    pub key: SharedString,
    pub destination: Destination,
    pub id: String,
    pub choices: Vec<Choice>,
    pub value: String,
}

#[derive(Default)]
struct Menu {
    motion: crate::motion::DropdownMotion<()>,
    last_cursor: usize,
    cursor: Option<usize>,
    scroll: ScrollHandle,
}

#[derive(Default)]
struct ChoiceWindows(std::collections::HashMap<gpui::AnyWindowHandle, gpui::WeakEntity<Menu>>);
impl gpui::Global for ChoiceWindows {}

/// One choice list per window, including any list still painting its exit.
fn open_choice(state: &Entity<Menu>, cursor: usize, window: &Window, cx: &mut App) {
    let lists = &mut cx.default_global::<ChoiceWindows>().0;
    lists.retain(|_, menu| menu.upgrade().is_some());
    if let Some(previous) = lists
        .insert(window.window_handle(), state.downgrade())
        .and_then(|menu| menu.upgrade())
        && previous != *state
    {
        previous.update(cx, |menu, cx| {
            menu.cursor = None;
            menu.motion.clear();
            cx.notify();
        });
    }
    state.update(cx, |menu, cx| {
        menu.cursor = Some(cursor);
        menu.scroll.scroll_to_item(cursor);
        cx.notify();
    });
}

impl RenderOnce for Control {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.key.clone(), cx, |_, _| Menu::default());
        let cursor = state.read(cx).cursor;
        let current = self
            .choices
            .iter()
            .position(|item| item.value == self.value);
        let label = current
            .map_or(self.value.as_str(), |index| {
                self.choices[index].label.current()
            })
            .to_owned();
        let trigger = self.trigger(label, current.unwrap_or(0), cursor.is_some(), &state);
        let frame = state.read(cx).motion.frame(cursor.map(|_| ()), window, cx);
        let last = state.read(cx).last_cursor;
        let viewport = window.viewport_size();
        div()
            .id(self.key.clone())
            .relative()
            .child(trigger)
            .when(cursor.is_some(), |root| {
                root.child(
                    deferred(
                        anchored().position(point(px(0.), px(0.))).child(
                            div()
                                .id("plugin-choice-scrim")
                                .w(viewport.width)
                                .h(viewport.height)
                                .occlude()
                                .on_mouse_down(MouseButton::Left, {
                                    let state = state.clone();
                                    move |_, _, cx| {
                                        cx.stop_propagation();
                                        close(&state, cx);
                                    }
                                }),
                        ),
                    )
                    .with_priority(1),
                )
            })
            .when_some(frame, |root, ((), pose)| {
                let selected = cursor.unwrap_or(last);
                let menu = self.menu(selected, viewport.height - theme::s_16(), &state, cx);
                let panel = pose.panel(menu, false);
                let panel = if cursor.is_some() {
                    panel
                } else {
                    crate::motion::inert(panel)
                };
                root.child(
                    div()
                        .absolute()
                        .right_0()
                        .top(theme::h_ctl() + theme::s_4())
                        .child(
                            deferred(
                                anchored()
                                    .anchor(Anchor::TopRight)
                                    .snap_to_window_with_margin(theme::s_8())
                                    .child(panel),
                            )
                            .with_priority(2),
                        ),
                )
            })
    }
}

impl Control {
    fn trigger(
        &self,
        label: String,
        current: usize,
        open: bool,
        state: &Entity<Menu>,
    ) -> AnyElement {
        let key_handler = self.key_handler(current, state);
        let state = state.clone();
        div()
            .id("plugin-choice")
            .debug_selector({
                let id = self.id.clone();
                move || format!("plugin-choice-{id}")
            })
            .a11y_combo(label.clone(), open)
            .key_stop()
            .h(theme::h_ctl())
            .min_w(theme::scaled_px(120.))
            .max_w(theme::scaled_px(250.))
            .pl(theme::s_12())
            .pr(theme::s_8())
            .flex()
            .items_center()
            .justify_between()
            .gap(theme::s_12())
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::line_strong())
            .cursor_pointer()
            .bg(if open {
                theme::wash_strong()
            } else {
                theme::wash()
            })
            .hover(|style| style.bg(theme::wash_strong()))
            .child(div().min_w_0().truncate().child(label))
            .child(crate::components::DropdownChevron(open))
            .on_click(move |_, window, cx| {
                if state.read(cx).cursor.is_some() {
                    close(&state, cx);
                    return;
                }
                open_choice(&state, current, window, cx);
            })
            .on_key_down(key_handler)
            .into_any_element()
    }

    fn key_handler(
        &self,
        current: usize,
        state: &Entity<Menu>,
    ) -> impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static {
        let (state, destination, id) = (state.clone(), self.destination.clone(), self.id.clone());
        let values = self
            .choices
            .iter()
            .map(|item| item.value.clone())
            .collect::<Vec<_>>();
        move |event, window, cx| {
            let cursor = state.read(cx).cursor;
            let last = values.len().saturating_sub(1);
            let key = &event.keystroke;
            if key.key == "tab" && cursor.is_some() {
                close(&state, cx);
                return;
            }
            if key.modifiers.modified() {
                return;
            }
            let at = cursor.unwrap_or(current).min(last);
            match key.key.as_str() {
                "escape" if cursor.is_some() => close(&state, cx),
                "enter" | "space" if cursor.is_some() => {
                    if let Some(value) = values.get(at) {
                        destination.set(&id, Value::String(value.clone()), cx);
                    }
                    close(&state, cx);
                }
                "up" | "down" | "home" | "end" | "f4" => {
                    let next = match key.key.as_str() {
                        "up" => at.saturating_sub(1),
                        "down" => (at + 1).min(last),
                        "home" => 0,
                        "end" => last,
                        _ => at,
                    };
                    if cursor.is_some() || key.key == "f4" {
                        open_choice(&state, next, window, cx);
                    } else if let Some(value) = values.get(next) {
                        destination.set(&id, Value::String(value.clone()), cx);
                    }
                }
                _ => return,
            }
            cx.stop_propagation();
        }
    }

    fn menu(
        &self,
        cursor: usize,
        height: gpui::Pixels,
        state: &Entity<Menu>,
        cx: &App,
    ) -> AnyElement {
        div()
            .id("plugin-choice-list")
            .debug_selector(|| "plugin-choice-list".to_owned())
            .occlude()
            .flex()
            .flex_col()
            .min_w(theme::scaled_px(120.))
            .max_w(theme::scaled_px(280.))
            .max_h(height)
            .overflow_y_scroll()
            .track_scroll(&state.read(cx).scroll)
            .p(theme::s_4())
            .map(|d| theme::frosted_surface(d, theme::r_8(), crate::theme::elev_menu(), true))
            .children(self.choices.iter().enumerate().map(|(index, choice)| {
                let selected = self.value == choice.value;
                let value = choice.value.clone();
                let (destination, id, state) =
                    (self.destination.clone(), self.id.clone(), state.clone());
                let label = choice.label.current().to_owned();
                div()
                    .id(index)
                    .debug_selector(move || format!("plugin-choice-item-{index}"))
                    .a11y(gpui::Role::ListItem, label.clone())
                    .flex_none()
                    .h(theme::h_ctl())
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .px(theme::s_8())
                    .rounded(theme::r_4())
                    .relative()
                    .child(crate::motion::selection_mark(
                        index == cursor,
                        div().rounded(theme::r_4()).bg(theme::wash()),
                    ))
                    .interaction_ink(crate::components::button_ink(
                        theme::wash_strong(),
                        theme::wash_strong(),
                        None,
                    ))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_none()
                            .size(theme::icon_sm())
                            .when(selected, |mark| {
                                mark.child(svg().path(Icon::Check.path()).size_full())
                            }),
                    )
                    .child(div().min_w_0().truncate().child(label))
                    .on_click(move |_, _, cx| {
                        destination.set(&id, Value::String(value.clone()), cx);
                        close(&state, cx);
                    })
            }))
            .into_any_element()
    }
}

fn close(state: &Entity<Menu>, cx: &mut App) {
    state.update(cx, |menu, cx| {
        if let Some(at) = menu.cursor.take() {
            menu.last_cursor = at;
        }
        cx.notify();
    });
}
