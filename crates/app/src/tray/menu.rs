//! The notification icon stays available after the last workspace closes.
//! Give its menu its own focusable window and use the regular menu tokens.
use crate::platform::tray::{self, TrayCommand as Command};
use crate::{
    assets::Icon,
    theme::{self, UiFont as _},
};
use gpui::{
    App, Context, FocusHandle, KeyDownEvent, Window, WindowBounds, WindowKind, WindowOptions, div,
    prelude::*, px, size, svg,
};

struct Menu {
    rows: Vec<(Command, String, bool)>,
    focus: FocusHandle,
    selected: Option<usize>,
}

pub(super) fn show(at: (i32, i32), cx: &mut App) {
    let rows = tray::menu_items();
    if rows.is_empty() {
        return;
    }
    let options = WindowOptions {
        kind: WindowKind::PopUp,
        titlebar: None,
        show: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_bounds: Some(WindowBounds::Windowed(gpui::Bounds::new(
            gpui::Point::default(),
            size(px(320.), px(200.)),
        ))),
        ..Default::default()
    };
    let opened = cx.open_window(options, |window, cx| {
        crate::workspace::apply_launcher_theme(window, cx);
        window.set_background_appearance(if theme::acrylic() {
            gpui::WindowBackgroundAppearance::Blurred
        } else {
            gpui::WindowBackgroundAppearance::Transparent
        });
        let separators = if rows[0].0 == Command::Update { 2. } else { 1. };
        let height = row_height() * rows.len() as f32
            + theme::s_8()
            + (theme::s_8() + px(1.)) * separators
            + px(2.);
        crate::popup::position_menu(window, at, size(theme::scaled_px(316.), height));
        crate::app_windows::bring_to_front(window, None);
        cx.new(|cx| {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            cx.observe_window_activation(window, |_, window, _| {
                if !window.is_window_active() {
                    window.remove_window();
                }
            })
            .detach();
            Menu {
                rows,
                focus,
                selected: None,
            }
        })
    });
    if let Err(err) = opened {
        log::warn!("tray menu: {err}");
        tray::fallback_menu();
    }
}

fn row_height() -> gpui::Pixels {
    theme::h_ctl_sm() + theme::s_4()
}

fn choose(command: Command, window: &mut Window) {
    window.remove_window();
    tray::send(command);
}

impl Menu {
    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.rows.len();
        match event.keystroke.key.as_str() {
            "escape" => window.remove_window(),
            "up" => self.selected = Some((self.selected.unwrap_or(0) + count - 1) % count),
            "down" => self.selected = Some(self.selected.map_or(0, |i| (i + 1) % count)),
            "enter" | "space" => {
                if let Some(i) = self.selected {
                    choose(self.rows[i].0, window);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for Menu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div()
            .id("tray-menu")
            .role(gpui::Role::Menu)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .flex()
            .flex_col()
            .py(theme::s_4())
            .map(theme::menu_surface)
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .overflow_y_scroll();
        for (i, (command, label, checked)) in self.rows.iter().enumerate() {
            let command = *command;
            if command == Command::Quit || (i > 0 && command == Command::Open) {
                panel = panel.child(
                    div()
                        .flex_none()
                        .h(px(1.))
                        .my(theme::s_4())
                        .mx(theme::s_8())
                        .bg(theme::line()),
                );
            }
            let icon = match command {
                Command::Open => Icon::Window,
                Command::ToggleTakeover if *checked => Icon::Check,
                Command::ToggleTakeover => Icon::Folder,
                Command::Quit => Icon::Power,
                Command::Update => Icon::KfDownload,
                #[cfg(feature = "plugins")]
                Command::Plugin(_) => Icon::Puzzle,
                Command::Menu(..) => continue,
            };
            panel = panel.child(
                div()
                    .id(("tray-row", i))
                    .role(gpui::Role::MenuItem)
                    .aria_label(label.clone())
                    .h(row_height())
                    .flex_none()
                    .mx(theme::s_4())
                    .px(theme::s_8())
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .rounded(theme::r_8())
                    .cursor_pointer()
                    .when(self.selected == Some(i), |row| row.bg(theme::wash_strong()))
                    .hover(|s| s.bg(theme::wash()))
                    .on_mouse_move(cx.listener(|this, _, _, cx| {
                        if this.selected.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_click(move |_, w, _| choose(command, w))
                    .child(
                        svg()
                            .path(icon.path())
                            .size(theme::icon())
                            .flex_none()
                            .text_color(if *checked {
                                theme::signal()
                            } else {
                                theme::text_muted()
                            }),
                    )
                    .child(div().min_w_0().truncate().child(label.clone())),
            );
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn tray_menu_keyboard_wraps(cx: &mut gpui::TestAppContext) {
        let (menu, cx) = cx.add_window_view(|window, cx| {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            Menu {
                rows: vec![
                    (Command::Open, "Open".into(), false),
                    (Command::ToggleTakeover, "Open folders".into(), true),
                    (Command::Quit, "Quit".into(), false),
                ],
                focus,
                selected: None,
            }
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("up");
        assert_eq!(menu.update(cx, |m, _| m.selected), Some(2));
        cx.simulate_keystrokes("down");
        assert_eq!(menu.update(cx, |m, _| m.selected), Some(0));
    }
}
