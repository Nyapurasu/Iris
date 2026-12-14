use std::path::{Path, PathBuf};

use gpui::{AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Window, div, prelude::*};
use iris_core::format::format_size;
use rust_i18n::t;

use super::rows::{group, text_button, wrapping_card};
use super::{Page, SettingsPanel};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::components::{
    Button, Dialog, DialogButtons, DialogSlot, DialogWidth, error_line, field, field_frame,
};
use crate::extensions::video_tools::{self, Action as VideoAction, InstalledKind};
use crate::extensions::{self, Action, Component, Status};
use crate::keynav::KeyStop as _;
use crate::text_input::TextInput;
use crate::theme;

pub(super) const TITLE: &str = "extensions.title";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum VideoInstallChoice {
    Bundled,
    Local,
}

pub(super) struct VideoInstallAsk {
    pub(super) focus: FocusHandle,
    pub(super) mode: VideoInstallChoice,
    pub(super) detected_path: Option<PathBuf>,
    pub(super) local_path: Entity<TextInput>,
    pub(super) error: Option<String>,
    pub(super) picking: bool,
}

impl SettingsPanel {
    pub(super) fn open_video_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let detected_path = video_tools::detect_local_ffmpeg();
        let (mode, initial) = match video_tools::installed_kind() {
            InstalledKind::Local { configured, .. } => (
                VideoInstallChoice::Local,
                configured
                    .as_ref()
                    .map_or_else(String::new, |path| path.display().to_string()),
            ),
            InstalledKind::Bundled | InstalledKind::NotInstalled => {
                (VideoInstallChoice::Bundled, String::new())
            }
        };
        let local_path = cx.new(|cx| {
            let mut input =
                TextInput::new(t!("video_convert.local_path_placeholder").into_owned(), cx)
                    .key_stop();
            if !initial.is_empty() {
                input.set_text(initial, cx);
            }
            input
        });
        cx.observe(&local_path, |this, _, cx| {
            if let Some(ask) = this.video_install.as_mut() {
                ask.error = None;
            }
            cx.notify();
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.video_install.show(VideoInstallAsk {
            focus,
            mode,
            detected_path,
            local_path,
            error: None,
            picking: false,
        });
        cx.notify();
    }

    pub(super) fn close_video_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.focus.clone();
        DialogSlot::dismiss(
            self,
            |this| &mut this.video_install,
            Some((&focus, window)),
            cx,
        );
    }

    fn set_video_install_choice(&mut self, mode: VideoInstallChoice, cx: &mut Context<Self>) {
        if let Some(ask) = self.video_install.as_mut() {
            ask.mode = mode;
            ask.error = None;
            cx.notify();
        }
    }

    fn browse_local_ffmpeg(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.video_install.as_mut() else {
            return;
        };
        if ask.picking {
            return;
        }
        ask.picking = true;
        let choice = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t!("video_convert.browse_ffmpeg").into_owned().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = choice.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if let Some(ask) = this.video_install.as_mut() {
                    ask.picking = false;
                    if let Ok(Ok(Some(paths))) = result
                        && let Some(path) = paths.into_iter().next()
                    {
                        ask.error = None;
                        let text = path.display().to_string();
                        ask.local_path
                            .update(cx, |input, cx| input.set_text(text, cx));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm_video_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.video_install.as_ref() else {
            return;
        };
        match ask.mode {
            VideoInstallChoice::Bundled => {
                self.close_video_install(window, cx);
                video_tools::manage(VideoAction::InstallBundled, cx);
            }
            VideoInstallChoice::Local => {
                let raw = ask.local_path.read(cx).committed_text();
                let trimmed = raw.trim();
                let chosen = if trimmed.is_empty() {
                    if ask.detected_path.is_none() && video_tools::detect_local_ffmpeg().is_none() {
                        if let Some(ask) = self.video_install.as_mut() {
                            ask.error = Some(t!("video_convert.local_not_found").into_owned());
                            cx.notify();
                        }
                        return;
                    }
                    None
                } else {
                    match video_tools::validate_local_ffmpeg(Path::new(trimmed)) {
                        Ok(valid) => Some(valid),
                        Err(error) => {
                            if let Some(ask) = self.video_install.as_mut() {
                                ask.error = Some(error.to_string());
                                cx.notify();
                            }
                            return;
                        }
                    }
                };
                self.close_video_install(window, cx);
                video_tools::manage(VideoAction::InstallLocal(chosen), cx);
            }
        }
    }
}

pub(super) fn draw(_: &Page<'_>, cx: &mut Context<SettingsPanel>) -> Vec<AnyElement> {
    let mut rows: Vec<_> = Component::ALL
        .iter()
        .map(|&component| {
            let state = extensions::status(component, cx);
            div()
                .id(component.id())
                .child(wrapping_card(
                    component.id(),
                    Icon::FileExt,
                    t!(component.title()).into_owned(),
                    Some(t!(component.description())),
                    actions(component, &state),
                ))
                .into_any_element()
        })
        .collect();
    let video = div()
        .id("video-conversion-extension")
        .child(wrapping_card(
            "video-conversion-extension",
            Icon::PlayBadge,
            t!("video_convert.title").into_owned(),
            Some(t!("video_convert.extension_desc")),
            video_actions(cx),
        ))
        .into_any_element();
    rows.push(video);
    vec![group(None, rows)]
}

fn video_install_option(
    id: &'static str,
    title: String,
    desc: String,
    selected: bool,
    on_select: impl Fn(&mut SettingsPanel, &mut Context<SettingsPanel>) + 'static,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .a11y(gpui::Role::RadioButton, title.clone())
        .aria_toggled(crate::a11y::toggled(selected))
        .key_stop()
        .w_full()
        .p(theme::s_12())
        .rounded(theme::r_8())
        .border_1()
        .border_color(if selected {
            theme::signal()
        } else {
            theme::line()
        })
        .bg(if selected {
            theme::wash_strong()
        } else {
            theme::wash()
        })
        .hover(|d| d.bg(theme::wash_strong()))
        .cursor_pointer()
        .flex()
        .flex_col()
        .gap(theme::s_4())
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            on_select(this, cx);
        }))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(theme::s_8())
                .child(
                    div()
                        .text_size(theme::fs_13())
                        .font_weight(theme::FW_STRONG)
                        .text_color(theme::text())
                        .child(title),
                )
                .when(selected, |d| {
                    d.child(crate::assets::tinted(
                        Icon::Check,
                        theme::icon_sm(),
                        theme::signal(),
                    ))
                }),
        )
        .child(
            div()
                .text_size(theme::fs_12())
                .text_color(theme::text_muted())
                .child(desc),
        )
        .into_any_element()
}

pub(super) fn video_install_dialog(
    panel: &SettingsPanel,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> Option<AnyElement> {
    let installed = video_tools::installed();
    panel
        .video_install
        .render(|ask, leaving| {
            let bundled = video_install_option(
                "video-install-bundled",
                t!("video_convert.mode_bundled").into_owned(),
                t!(
                    "video_convert.mode_bundled_desc",
                    version = video_tools::bundled_version(),
                    size = video_tools::bundled_package_size_label()
                )
                .into_owned(),
                ask.mode == VideoInstallChoice::Bundled,
                |this, cx| this.set_video_install_choice(VideoInstallChoice::Bundled, cx),
                cx,
            );
            let local = video_install_option(
                "video-install-local",
                t!("video_convert.mode_local").into_owned(),
                t!("video_convert.mode_local_desc").into_owned(),
                ask.mode == VideoInstallChoice::Local,
                |this, cx| this.set_video_install_choice(VideoInstallChoice::Local, cx),
                cx,
            );
            let confirm_label = if installed {
                t!("video_convert.apply_source")
            } else {
                t!("extensions.install")
            }
            .into_owned();
            let local_section = (ask.mode == VideoInstallChoice::Local)
                .then(|| video_local_section(ask, leaving, window, cx));
            let dialog = Dialog::new(
                "video-install-dialog",
                t!("video_convert.install_dialog_title").into_owned(),
            )
            .debug_selector(|| "video-install-dialog".to_owned())
            .width(DialogWidth::Form)
            .message(t!("video_convert.install_dialog_desc").into_owned())
            .focus_scope(&ask.focus)
            .on_cancel({
                let panel = cx.weak_entity();
                move |window, cx| {
                    let _ = panel.update(cx, |this, cx| this.close_video_install(window, cx));
                }
            })
            .on_dismiss(cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                this.close_video_install(window, cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::s_8())
                    .child(bundled)
                    .child(local),
            )
            .children(local_section)
            .buttons(DialogButtons::new(
                Button::new("video-install-cancel", t!("confirm.cancel").into_owned()).on_click(
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_video_install(window, cx);
                    }),
                ),
                Button::new("video-install-confirm", confirm_label).on_click(cx.listener(
                    |this, _: &ClickEvent, window, cx| {
                        this.confirm_video_install(window, cx);
                    },
                )),
            ));
            Some(dialog)
        })
        .map(IntoElement::into_any_element)
}

fn video_local_section(
    ask: &VideoInstallAsk,
    leaving: bool,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let detected = ask.detected_path.as_ref().map_or_else(
        || t!("video_convert.local_not_detected").into_owned(),
        |path| {
            t!(
                "video_convert.local_detected",
                path = path.display().to_string()
            )
            .into_owned()
        },
    );
    let path_field = if leaving {
        field_frame(false)
            .child(ask.local_path.read(cx).committed_text())
            .into_any_element()
    } else {
        field(&ask.local_path, window, cx).into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .gap(theme::s_8())
        .pt(theme::s_4())
        .child(
            div()
                .text_size(theme::fs_12())
                .text_color(theme::text_muted())
                .child(detected),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .child(div().flex_1().min_w_0().child(path_field))
                .child(
                    Button::new(
                        "video-install-browse",
                        t!("video_convert.browse").into_owned(),
                    )
                    .disabled(ask.picking)
                    .on_click(cx.listener(
                        |this, _: &ClickEvent, window, cx| {
                            this.browse_local_ffmpeg(window, cx);
                        },
                    )),
                ),
        )
        .children(ask.error.clone().map(error_line))
        .into_any_element()
}

fn video_actions(cx: &mut Context<SettingsPanel>) -> AnyElement {
    let state = video_tools::management(cx);
    let installed = video_tools::installed();
    let (detail, missing_local) = video_tools::detail_label();
    let feedback = match state.busy {
        Some(VideoAction::Check) => Some(t!("extensions.checking").into_owned()),
        Some(VideoAction::InstallBundled | VideoAction::InstallLocal(_)) => {
            Some(t!("extensions.installing").into_owned())
        }
        Some(VideoAction::Remove) => Some(t!("extensions.removing").into_owned()),
        None => state
            .feedback
            .as_ref()
            .map(|result| match result {
                Ok(message) | Err(message) => message.clone(),
            })
            .or_else(|| (!installed).then(|| t!("extensions.not_installed").into_owned())),
    };
    let busy = state.busy.is_some();
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap(theme::s_4())
        .child(
            div()
                .text_right()
                .text_size(theme::fs_12())
                .text_color(if missing_local {
                    theme::danger()
                } else {
                    theme::text_muted()
                })
                .child(format!("{} · {}", video_tools::status(), detail)),
        )
        .when_some(feedback, |d, feedback| {
            d.child(
                div()
                    .text_right()
                    .text_size(theme::fs_12())
                    .text_color(if matches!(state.feedback, Some(Err(_))) {
                        theme::danger()
                    } else {
                        theme::text_muted()
                    })
                    .child(feedback),
            )
        })
        .child(video_action_buttons(installed, busy, cx))
        .into_any_element()
}

fn video_action_buttons(
    installed: bool,
    busy: bool,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let manage_button = |id, label, action: VideoAction| {
        Button::new(id, label)
            .in_row()
            .key_stop()
            .disabled(busy)
            .on_click(move |_, _, cx| video_tools::manage(action.clone(), cx))
    };
    div()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(theme::s_8())
        .child(manage_button(
            "video-extension-check",
            t!("extensions.check").into_owned(),
            VideoAction::Check,
        ))
        .when(installed, |d| {
            d.child(
                Button::new(
                    "video-extension-change",
                    t!("video_convert.change_source").into_owned(),
                )
                .in_row()
                .key_stop()
                .disabled(busy)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.open_video_install(window, cx);
                })),
            )
            .child(manage_button(
                "video-extension-remove",
                t!("extensions.remove").into_owned(),
                VideoAction::Remove,
            ))
        })
        .when(!installed, |d| {
            d.child(
                Button::new(
                    "video-extension-install",
                    t!("extensions.install").into_owned(),
                )
                .in_row()
                .key_stop()
                .disabled(busy)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.open_video_install(window, cx);
                })),
            )
        })
        .into_any_element()
}

#[expect(
    clippy::too_many_lines,
    reason = "builds extension status, runtime picker, and action buttons together"
)]
fn actions(component: Component, state: &Status) -> AnyElement {
    let local = &state.local;
    let status = if let Some(action) = &state.busy {
        t!(match action {
            Action::Read => "extensions.reading",
            Action::Check => "extensions.checking",
            Action::InstallLatest | Action::Install(_) => "extensions.installing",
            Action::Remove => "extensions.removing",
        })
    } else if let Some(error) = &state.error {
        error.label()
    } else if local.damaged {
        t!("extensions.damaged")
    } else if let Some(installed) = &local.installed {
        if installed.compatible(component) {
            t!(
                "extensions.installed",
                version = installed.version_label(),
                size = format_size(installed.size())
            )
        } else {
            t!("extensions.incompatible")
        }
    } else if let Some(release) = &state.available {
        if release.compatible(component) {
            t!("extensions.available", version = release.version_label())
        } else {
            t!("extensions.incompatible")
        }
    } else if state.checked {
        t!("extensions.unpublished")
    } else {
        t!("extensions.not_installed")
    };
    let mut controls = div().flex().flex_wrap().justify_end().gap(theme::s_8());
    if state.busy.is_none() {
        if local.installed.is_none() && !local.damaged {
            if !local.cleanup_pending {
                controls = controls.child(button(
                    component,
                    "component-install",
                    t!("extensions.install"),
                    Action::InstallLatest,
                ));
            }
        } else {
            controls = controls.child(button(
                component,
                "component-check",
                t!("extensions.check"),
                Action::Check,
            ));
            if let Some(release) = state.available.as_ref().filter(|r| {
                r.compatible(component)
                    && (local.damaged
                        || local.installed.as_ref().is_some_and(|installed| {
                            !installed.compatible(component) || installed.version() < r.version()
                        }))
            }) {
                controls = controls.child(button(
                    component,
                    "component-update",
                    t!("extensions.update", size = format_size(release.size())),
                    Action::Install(release.clone()),
                ));
            }
        }
        if local.installed.is_some() || local.damaged || local.partial_download {
            let label = if local.installed.is_some() || local.damaged {
                t!("extensions.remove")
            } else {
                t!("extensions.discard_download")
            };
            controls = controls.child(button(component, "component-remove", label, Action::Remove));
        }
    }
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap(theme::s_4())
        .child(
            div()
                .text_right()
                .text_size(theme::fs_12())
                .text_color(if state.error.is_some() {
                    theme::danger()
                } else {
                    theme::text_muted()
                })
                .child(status.into_owned()),
        )
        .when(local.cleanup_pending && state.busy.is_none(), |d| {
            d.child(
                div()
                    .text_right()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(t!("extensions.cleanup_pending").into_owned()),
            )
        })
        .when_some(state.recovered.as_ref(), |d, path| {
            d.child(
                div().text_size(theme::fs_12()).child(
                    t!("extensions.recovered", path = path.display().to_string()).into_owned(),
                ),
            )
        })
        .child(controls)
        .into_any_element()
}

fn button(
    component: Component,
    id: &'static str,
    label: impl std::fmt::Display,
    action: Action,
) -> AnyElement {
    text_button(id, label, move |_, _, cx: &mut App| {
        extensions::start(component, action.clone(), cx);
    })
}
