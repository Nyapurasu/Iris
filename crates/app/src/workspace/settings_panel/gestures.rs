//! Settings › Gestures: unified settings for right-button mouse gestures and touchpad two-finger
//! swipes & pinch-to-zoom, including user-defined actions such as jumping to a specific folder.

use std::borrow::Cow;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable as _, SharedString, Window, div,
    prelude::*,
};
use rust_i18n::t;

use super::rows::{
    Ui, card, choice, group, nested, nested_row, set, switch, text_button, wrapping_card,
};
use super::{Page, SettingsPanel};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::keynav::KeyStop as _;
use crate::settings::{
    GESTURE_STROKE_PRESETS, GestureAction, GestureActionKind, MouseGestureBinding, Settings,
    SwipeSensitivity, default_mouse_gesture_bindings, format_gesture_stroke,
    normalize_gesture_stroke,
};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

/// Local UI state owned by [`SettingsPanel`] for editing mouse & touchpad gestures.
pub(super) struct GesturesState {
    /// Draft stroke preset when adding/updating a mouse gesture (e.g. `"DR"`).
    pub(super) new_stroke: String,
    /// Draft action kind when adding/updating a mouse gesture.
    pub(super) new_action: GestureActionKind,
    /// Draft custom stroke input (optional manual `L`/`R`/`U`/`D` entry).
    pub(super) stroke_input: Entity<TextInput>,
    /// Draft folder path when `new_action == GestureActionKind::OpenFolder`.
    pub(super) folder_input: Entity<TextInput>,
    /// Folder path input for `swipe_right_action` when set to `OpenFolder`.
    pub(super) swipe_right_folder: Entity<TextInput>,
    /// Folder path input for `swipe_left_action` when set to `OpenFolder`.
    pub(super) swipe_left_folder: Entity<TextInput>,
    /// Currently selected binding index whose folder path is being edited (if any).
    pub(super) editing_folder: Option<usize>,
    /// Folder path editor for an existing mouse gesture binding.
    pub(super) edit_folder_input: Entity<TextInput>,
}

impl GesturesState {
    pub(super) fn new(s: &Settings, cx: &mut Context<SettingsPanel>) -> Self {
        let stroke_input = cx.new(|cx| {
            let mut input = TextInput::new("DR", cx).key_stop();
            input.set_text("DR", cx);
            input
        });
        let folder_input = cx.new(|cx| {
            TextInput::new(t!("gestures.folder_placeholder").into_owned(), cx).key_stop()
        });
        let swipe_right_folder = cx.new(|cx| {
            let mut input =
                TextInput::new(t!("gestures.folder_placeholder").into_owned(), cx).key_stop();
            if let Some(p) = s.swipe_right_action.folder_path() {
                input.set_text(p, cx);
            }
            input
        });
        let swipe_left_folder = cx.new(|cx| {
            let mut input =
                TextInput::new(t!("gestures.folder_placeholder").into_owned(), cx).key_stop();
            if let Some(p) = s.swipe_left_action.folder_path() {
                input.set_text(p, cx);
            }
            input
        });
        let edit_folder_input = cx.new(|cx| {
            TextInput::new(t!("gestures.folder_placeholder").into_owned(), cx).key_stop()
        });
        Self {
            new_stroke: "DR".to_owned(),
            new_action: GestureActionKind::OpenFolder,
            stroke_input,
            folder_input,
            swipe_right_folder,
            swipe_left_folder,
            editing_folder: None,
            edit_folder_input,
        }
    }

    pub(super) fn subscribe(&self, cx: &mut Context<SettingsPanel>) -> Vec<gpui::Subscription> {
        let s1 = cx.subscribe(
            &self.swipe_right_folder,
            |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed | InputEvent::Confirm) {
                    let path = input.read(cx).text().trim().to_owned();
                    set(cx, move |st| {
                        if matches!(st.swipe_right_action, GestureAction::OpenFolder { .. }) {
                            st.swipe_right_action = GestureAction::OpenFolder { path };
                        }
                    });
                    cx.notify();
                }
                let _ = this;
            },
        );
        let s2 = cx.subscribe(
            &self.swipe_left_folder,
            |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed | InputEvent::Confirm) {
                    let path = input.read(cx).text().trim().to_owned();
                    set(cx, move |st| {
                        if matches!(st.swipe_left_action, GestureAction::OpenFolder { .. }) {
                            st.swipe_left_action = GestureAction::OpenFolder { path };
                        }
                    });
                    cx.notify();
                }
                let _ = this;
            },
        );
        let s3 = cx.subscribe(&self.stroke_input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Changed | InputEvent::Confirm) {
                let norm = normalize_gesture_stroke(input.read(cx).text());
                if !norm.is_empty() {
                    this.gestures.new_stroke = norm;
                    cx.notify();
                }
            }
        });
        let s4 = cx.subscribe(
            &self.edit_folder_input,
            |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Changed | InputEvent::Confirm)
                    && let Some(ix) = this.gestures.editing_folder
                {
                    let path = input.read(cx).text().trim().to_owned();
                    set(cx, move |st| {
                        if let Some(binding) = st.mouse_gesture_bindings.get_mut(ix)
                            && matches!(binding.action, GestureAction::OpenFolder { .. })
                        {
                            binding.action = GestureAction::OpenFolder { path };
                        }
                    });
                    if matches!(event, InputEvent::Confirm) {
                        this.gestures.editing_folder = None;
                    }
                    cx.notify();
                }
            },
        );
        vec![s1, s2, s3, s4]
    }
}

fn action_options() -> Vec<(GestureActionKind, Cow<'static, str>)> {
    GestureActionKind::ALL
        .into_iter()
        .map(|k| (k, k.label()))
        .collect()
}

pub(super) fn draw(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> Vec<AnyElement> {
    let Page {
        s,
        panel,
        ui,
        window,
    } = *p;
    let mouse_group = group(
        Some(t!("settings.gestures_mouse_group")),
        draw_mouse_section(s, panel, ui, window, cx),
    );
    let touchpad_group = group(
        Some(t!("settings.gestures_touchpad_group")),
        draw_touchpad_section(s, panel, ui, window, cx),
    );
    vec![mouse_group, touchpad_group]
}

fn draw_mouse_section(
    s: &Settings,
    panel: &SettingsPanel,
    ui: &Ui,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> Vec<AnyElement> {
    let mut cards = Vec::new();
    cards.push(nested(
        card(
            Icon::Pointer,
            t!("settings.mouse_gestures"),
            Some(t!("settings.mouse_gestures_desc")),
            switch("mouse-gestures", s.mouse_gestures, |st| {
                st.mouse_gestures = !st.mouse_gestures;
            }),
        ),
        if s.mouse_gestures {
            vec![nested_row(
                Icon::Folder,
                t!("settings.mouse_gestures_on_items"),
                Some(t!("settings.mouse_gestures_on_items_desc")),
                switch("mouse-gestures-items", s.mouse_gestures_on_items, |st| {
                    st.mouse_gestures_on_items = !st.mouse_gestures_on_items;
                }),
            )]
        } else {
            super::search::forget(&t!("settings.mouse_gestures_on_items"));
            Vec::new()
        },
    ));

    if !s.mouse_gestures {
        return cards;
    }

    let options = action_options();
    let mut binding_rows: Vec<AnyElement> = Vec::with_capacity(s.mouse_gesture_bindings.len());
    for (ix, binding) in s.mouse_gesture_bindings.iter().enumerate() {
        binding_rows.push(draw_binding_row(
            ix, binding, &options, panel, ui, window, cx,
        ));
    }
    if !binding_rows.is_empty() {
        let panel = cx.entity();
        cards.push(nested(
            card(
                Icon::Swipe,
                t!("settings.mouse_gestures_bindings"),
                Some(t!("settings.mouse_gestures_bindings_desc")),
                text_button(
                    "mouse-gestures-reset",
                    t!("settings.gestures_reset"),
                    move |_: &ClickEvent, _, cx| {
                        panel.update(cx, |panel, _| panel.gestures.editing_folder = None);
                        set(cx, |st| {
                            st.mouse_gesture_bindings = default_mouse_gesture_bindings();
                        });
                    },
                ),
            ),
            binding_rows,
        ));
    }

    cards.push(draw_add_gesture_card(panel, &options, ui, window, cx));
    cards
}

// Deleting an earlier binding shifts the editor with its row.
fn after_removal(editing: Option<usize>, removed: usize) -> Option<usize> {
    editing
        .filter(|&row| row != removed)
        .map(|row| row - usize::from(row > removed))
}

#[expect(
    clippy::too_many_lines,
    reason = "binding row renders stroke badge, action picker, inline folder editor, and delete button"
)]
fn draw_binding_row(
    ix: usize,
    binding: &MouseGestureBinding,
    options: &[(GestureActionKind, Cow<'static, str>)],
    panel: &SettingsPanel,
    ui: &Ui,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let dropdown_id = format!("mg-act-{ix}");
    let arrows = format_gesture_stroke(&binding.stroke);
    let current_kind = binding.action.kind();
    let existing_path = binding.action.folder_path().map(str::to_owned);
    let existing_path_for_edit = existing_path.clone().unwrap_or_default();
    let panel_entity = cx.entity();
    let is_editing = panel.gestures.editing_folder == Some(ix);

    let controls = div()
        .flex()
        .items_center()
        .gap(theme::s_8())
        .when(crate::a11y::active(), |d| {
            d.child(crate::a11y::label_scope(arrows.clone().into()))
        })
        .child(choice(
            dropdown_id,
            options,
            current_kind,
            move |st, kind| {
                if let Some(b) = st.mouse_gesture_bindings.get_mut(ix) {
                    b.action = kind.into_action(existing_path.as_deref());
                }
            },
            ui,
        ))
        .when(crate::a11y::active(), |d| {
            d.child(crate::a11y::end_label_scope())
        })
        .when(current_kind == GestureActionKind::OpenFolder, |d| {
            let panel_for_btn = panel_entity.clone();
            let label = if is_editing {
                t!("gestures.done").into_owned()
            } else {
                t!("gestures.edit_folder").into_owned()
            };
            d.child(
                div()
                    .id(("mg-folder-edit", ix))
                    .a11y_button(label.clone())
                    .key_stop()
                    .h(theme::scaled_px(28.))
                    .px(theme::s_12())
                    .rounded(theme::r_4())
                    .border_1()
                    .border_color(theme::line_strong())
                    .bg(theme::surface())
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(theme::fs_12())
                    .text_color(theme::text())
                    .hover(|s| s.bg(theme::wash()))
                    .child(label)
                    .on_click(move |_: &ClickEvent, window, cx| {
                        let path = existing_path_for_edit.clone();
                        panel_for_btn.update(cx, |this, cx| {
                            if this.gestures.editing_folder == Some(ix) {
                                this.gestures.editing_folder = None;
                            } else {
                                this.gestures.editing_folder = Some(ix);
                                this.gestures.edit_folder_input.update(cx, |inp, cx| {
                                    inp.set_text(&path, cx);
                                });
                                window.focus(&this.gestures.edit_folder_input.focus_handle(cx), cx);
                            }
                            cx.notify();
                        });
                    }),
            )
        })
        .child(
            div()
                .id(("mg-remove", ix))
                .a11y_button(t!("settings.gestures_remove").into_owned())
                .key_stop()
                .size(theme::scaled_px(28.))
                .rounded(theme::r_4())
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(theme::wash()))
                .child(crate::assets::tinted(
                    Icon::Trash,
                    theme::icon(),
                    theme::text_subtle(),
                ))
                .on_click(move |_: &ClickEvent, _, cx| {
                    set(cx, move |st| {
                        if ix < st.mouse_gesture_bindings.len() {
                            st.mouse_gesture_bindings.remove(ix);
                        }
                    });
                    panel_entity.update(cx, |this, cx| {
                        this.gestures.editing_folder =
                            after_removal(this.gestures.editing_folder, ix);
                        cx.notify();
                    });
                }),
        );

    let badge = div()
        .flex()
        .items_center()
        .gap(theme::s_8())
        .child(
            div()
                .min_w(theme::scaled_px(64.))
                .h(theme::scaled_px(28.))
                .px(theme::s_8())
                .rounded(theme::r_4())
                .bg(theme::signal_wash())
                .border_1()
                .border_color(theme::signal_line())
                .flex()
                .items_center()
                .justify_center()
                .font_weight(theme::FW_STRONG)
                .text_size(theme::fs_13())
                .text_color(theme::signal())
                .child(SharedString::from(arrows)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(theme::fs_13())
                        .text_color(theme::text())
                        .child(SharedString::from(binding.action.badge_label())),
                )
                .when_some(
                    binding
                        .action
                        .folder_path()
                        .filter(|p| !p.trim().is_empty()),
                    |d, path| {
                        d.child(
                            div()
                                .text_size(theme::fs_11())
                                .text_color(theme::text_muted())
                                .child(SharedString::from(path.to_owned())),
                        )
                    },
                ),
        );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(theme::s_8())
        .px(theme::s_16())
        .py(theme::s_8())
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(theme::s_12())
                .child(badge)
                .child(controls),
        )
        .when(is_editing, |d| {
            let focused = panel
                .gestures
                .edit_folder_input
                .focus_handle(cx)
                .is_focused(window);
            d.child(folder_field(&panel.gestures.edit_folder_input, focused))
        })
        .into_any_element()
}

#[expect(
    clippy::too_many_lines,
    reason = "add-gesture card combines stroke picker, custom stroke input, action picker, and folder path"
)]
fn draw_add_gesture_card(
    panel: &SettingsPanel,
    options: &[(GestureActionKind, Cow<'static, str>)],
    ui: &Ui,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let panel_entity = cx.entity();
    let stroke_presets: Vec<(usize, Cow<'static, str>)> = GESTURE_STROKE_PRESETS
        .iter()
        .enumerate()
        .map(|(ix, &s)| {
            let label = format!("{} ({s})", format_gesture_stroke(s));
            (ix, Cow::Owned(label))
        })
        .collect();
    let cur_stroke_ix = GESTURE_STROKE_PRESETS
        .iter()
        .position(|&s| s.eq_ignore_ascii_case(&panel.gestures.new_stroke))
        .unwrap_or(0);
    let cur_action = panel.gestures.new_action;
    let panel_for_stroke = panel_entity.clone();
    let panel_for_action = panel_entity.clone();
    let panel_for_add = panel_entity;

    let stroke_focused = panel
        .gestures
        .stroke_input
        .focus_handle(cx)
        .is_focused(window);
    let folder_focused = panel
        .gestures
        .folder_input
        .focus_handle(cx)
        .is_focused(window);

    let body = div()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(theme::s_8())
        .child(super::rows::choice_with(
            "mg-new-stroke",
            &stroke_presets,
            cur_stroke_ix,
            move |ix, cx: &mut App| {
                if let Some(&stroke) = GESTURE_STROKE_PRESETS.get(ix) {
                    panel_for_stroke.update(cx, |this, cx| {
                        stroke.clone_into(&mut this.gestures.new_stroke);
                        this.gestures.stroke_input.update(cx, |inp, cx| {
                            inp.set_text(stroke, cx);
                        });
                        cx.notify();
                    });
                }
            },
            None,
            ui,
        ))
        .child(
            div()
                .w(theme::scaled_px(88.))
                .h(theme::scaled_px(28.))
                .px(theme::s_8())
                .rounded(theme::r_4())
                .bg(theme::surface())
                .border_1()
                .border_color(if stroke_focused {
                    theme::signal_line()
                } else {
                    theme::line_strong()
                })
                .flex()
                .items_center()
                .child(panel.gestures.stroke_input.clone()),
        )
        .child(super::rows::choice_with(
            "mg-new-action",
            options,
            cur_action,
            move |kind, cx: &mut App| {
                panel_for_action.update(cx, |this, cx| {
                    this.gestures.new_action = kind;
                    cx.notify();
                });
            },
            None,
            ui,
        ))
        .when(cur_action == GestureActionKind::OpenFolder, |d| {
            d.child(
                div()
                    .min_w(theme::scaled_px(220.))
                    .flex_1()
                    .child(folder_field(&panel.gestures.folder_input, folder_focused)),
            )
        })
        .child(text_button(
            "mg-add-btn",
            t!("settings.gestures_add"),
            move |_: &ClickEvent, _, cx| {
                let (stroke, kind, folder) = panel_for_add.read_with(cx, |this, cx| {
                    let raw = this.gestures.stroke_input.read(cx).text().to_owned();
                    let stroke = normalize_gesture_stroke(&raw);
                    let stroke = if stroke.is_empty() {
                        this.gestures.new_stroke.clone()
                    } else {
                        stroke
                    };
                    let folder = this.gestures.folder_input.read(cx).text().trim().to_owned();
                    (stroke, this.gestures.new_action, folder)
                });
                if stroke.is_empty() {
                    return;
                }
                let action = kind.into_action(Some(&folder));
                set(cx, move |st| {
                    if let Some(existing) = st
                        .mouse_gesture_bindings
                        .iter_mut()
                        .find(|b| b.stroke.eq_ignore_ascii_case(&stroke))
                    {
                        existing.action = action;
                    } else {
                        st.mouse_gesture_bindings
                            .push(MouseGestureBinding { stroke, action });
                    }
                });
            },
        ));

    wrapping_card(
        "mouse-gestures-add",
        Icon::Plus,
        t!("settings.mouse_gestures_add"),
        Some(t!("settings.mouse_gestures_add_desc")),
        body.into_any_element(),
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "touchpad card lists swipe actions, folder inputs, direction, sensitivity, and pinch zoom"
)]
fn draw_touchpad_section(
    s: &Settings,
    panel: &SettingsPanel,
    ui: &Ui,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> Vec<AnyElement> {
    let options = action_options();
    let right_kind = s.swipe_right_action.kind();
    let left_kind = s.swipe_left_action.kind();
    let right_path = s.swipe_right_action.folder_path().map(str::to_owned);
    let left_path = s.swipe_left_action.folder_path().map(str::to_owned);

    let swipe_card = nested(
        card(
            Icon::Swipe,
            t!("settings.swipe_nav"),
            Some(t!("settings.swipe_nav_desc")),
            switch("swipe-nav", s.swipe_nav, |st| {
                st.swipe_nav = !st.swipe_nav;
            }),
        ),
        if s.swipe_nav {
            let mut rows = vec![nested_row(
                Icon::ArrowRight,
                t!("settings.swipe_right_action"),
                None,
                choice(
                    "swipe-right-action",
                    &options,
                    right_kind,
                    move |st, kind| {
                        st.swipe_right_action = kind.into_action(right_path.as_deref());
                    },
                    ui,
                ),
            )];
            if right_kind == GestureActionKind::OpenFolder {
                let focused = panel
                    .gestures
                    .swipe_right_folder
                    .focus_handle(cx)
                    .is_focused(window);
                rows.push(
                    div()
                        .w_full()
                        .px(theme::s_16())
                        .pb(theme::s_8())
                        .child(folder_field(&panel.gestures.swipe_right_folder, focused))
                        .into_any_element(),
                );
            }
            rows.push(nested_row(
                Icon::ArrowLeft,
                t!("settings.swipe_left_action"),
                None,
                choice(
                    "swipe-left-action",
                    &options,
                    left_kind,
                    move |st, kind| {
                        st.swipe_left_action = kind.into_action(left_path.as_deref());
                    },
                    ui,
                ),
            ));
            if left_kind == GestureActionKind::OpenFolder {
                let focused = panel
                    .gestures
                    .swipe_left_folder
                    .focus_handle(cx)
                    .is_focused(window);
                rows.push(
                    div()
                        .w_full()
                        .px(theme::s_16())
                        .pb(theme::s_8())
                        .child(folder_field(&panel.gestures.swipe_left_folder, focused))
                        .into_any_element(),
                );
            }
            rows.push(nested_row(
                Icon::Refresh,
                t!("settings.swipe_reversed"),
                None,
                switch("swipe-reversed", s.swipe_reversed, |st| {
                    st.swipe_reversed = !st.swipe_reversed;
                }),
            ));
            rows.push(nested_row(
                Icon::Sliders,
                t!("settings.swipe_sensitivity"),
                None,
                choice(
                    "swipe-sensitivity",
                    &[
                        (SwipeSensitivity::Low, t!("settings.swipe_low")),
                        (SwipeSensitivity::Medium, t!("settings.swipe_medium")),
                        (SwipeSensitivity::High, t!("settings.swipe_high")),
                    ],
                    s.swipe_sensitivity,
                    |st, v| st.swipe_sensitivity = v,
                    ui,
                ),
            ));
            rows
        } else {
            super::search::forget(&t!("settings.swipe_right_action"));
            super::search::forget(&t!("settings.swipe_left_action"));
            super::search::forget(&t!("settings.swipe_reversed"));
            super::search::forget(&t!("settings.swipe_sensitivity"));
            Vec::new()
        },
    );

    let pinch_card = card(
        Icon::Dimensions,
        t!("settings.pinch_zoom"),
        Some(t!("settings.pinch_zoom_desc")),
        switch("pinch-zoom", s.pinch_zoom, |st| {
            st.pinch_zoom = !st.pinch_zoom;
        }),
    );

    vec![swipe_card, pinch_card]
}

fn folder_field(input: &Entity<TextInput>, focused: bool) -> AnyElement {
    div()
        .w_full()
        .h(theme::scaled_px(28.))
        .px(theme::s_8())
        .rounded(theme::r_4())
        .bg(theme::surface())
        .border_1()
        .border_color(if focused {
            theme::signal_line()
        } else {
            theme::line_strong()
        })
        .flex()
        .items_center()
        .child(input.clone())
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::after_removal;

    #[test]
    fn removing_a_binding_preserves_the_edited_gesture() {
        assert_eq!(after_removal(None, 0), None);
        assert_eq!(after_removal(Some(0), 0), None);
        assert_eq!(after_removal(Some(2), 0), Some(1));
        assert_eq!(after_removal(Some(1), 2), Some(1));
    }
}
