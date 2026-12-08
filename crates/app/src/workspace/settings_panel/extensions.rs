use gpui::{AnyElement, App, Context, div, prelude::*};
use iris_core::format::format_size;
use rust_i18n::t;

use super::rows::{group, text_button, wrapping_card};
use super::{Page, SettingsPanel};
use crate::assets::Icon;
use crate::extensions::{self, Action, Component, Status};
use crate::theme;

pub(super) const TITLE: &str = "extensions.title";

pub(super) fn draw(_: &Page<'_>, cx: &mut Context<SettingsPanel>) -> Vec<AnyElement> {
    let rows = Component::ALL.iter().map(|&component| {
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
    });
    vec![group(None, rows.collect())]
}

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
        .child(buttons(component, state))
        .into_any_element()
}

fn buttons(component: Component, state: &Status) -> gpui::Div {
    let local = &state.local;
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
    controls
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
