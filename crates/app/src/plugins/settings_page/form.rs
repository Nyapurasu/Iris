//! Draft values for a plug-in command's host-rendered form.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{AnyElement, App, Entity, Task, div, prelude::*};
use iris_plugin_api::request::form::{Issue, Preview, PreviewId};
use rust_i18n::t;
use serde_json::Value;

use super::{Installed, set_option, status};
use crate::theme;

type Request = Rc<dyn Fn(PreviewId, &BTreeMap<String, Value>, &mut App)>;
type Apply = Rc<dyn Fn(Vec<String>, &mut App) -> Result<(), &'static str>>;

pub(super) enum Action {
    Command(Box<dyn FnOnce(&mut App)>),
    Rename(Rename),
}

pub(super) struct Rename {
    pub(super) originals: Vec<String>,
    pub(super) request: Request,
    pub(super) apply: Apply,
    pub(super) revision: u64,
    pub(super) requested: bool,
    pub(super) result: Option<Preview>,
    pub(super) error: Option<&'static str>,
    pub(super) task: Option<Task<()>>,
}

impl Rename {
    pub(super) fn new(
        originals: Vec<String>,
        request: impl Fn(PreviewId, &BTreeMap<String, Value>, &mut App) + 'static,
        apply: impl Fn(Vec<String>, &mut App) -> Result<(), &'static str> + 'static,
    ) -> Self {
        Self {
            originals,
            request: Rc::new(request),
            apply: Rc::new(apply),
            revision: 0,
            requested: false,
            result: None,
            error: None,
            task: None,
        }
    }

    pub(super) fn receive(&mut self, result: Preview) -> bool {
        if !self.requested
            || self.revision != result.id.revision
            || result.rows.len() > self.originals.len()
        {
            return false;
        }
        self.requested = false;
        self.result = Some(result);
        self.error = None;
        self.task.take();
        true
    }

    pub(super) fn names(&self) -> Option<Vec<String>> {
        if !self.can_apply() {
            return None;
        }
        self.result
            .as_ref()?
            .rows
            .iter()
            .map(|row| row.name.clone())
            .collect()
    }

    pub(super) fn can_apply(&self) -> bool {
        self.result.as_ref().is_some_and(|result| {
            result.message.is_none()
                && !self.originals.is_empty()
                && result.rows.len() == self.originals.len()
                && result.rows.iter().all(|row| {
                    row.issue.is_none()
                        && row.name.as_ref().is_some_and(|name| {
                            name.trim() == name && iris_core::path::validate_file_name(name).is_ok()
                        })
                })
        })
    }

    pub(super) fn render(&self) -> AnyElement {
        let rows = self
            .result
            .as_ref()
            .map_or(&[][..], |preview| preview.rows.as_slice());
        div()
            .id("plugin-rename-preview")
            .debug_selector(|| "plugin-rename-preview".to_owned())
            .flex()
            .flex_col()
            .w_1_2()
            .min_w_0()
            .h_full()
            .border_l_1()
            .border_color(theme::line())
            .p(theme::s_16())
            .gap(theme::s_8())
            .child(div().flex_none().child(t!("ctx.preview").into_owned()))
            .when_some(self.error, |panel, error| {
                panel.child(status(if error == "file_context_changed" {
                    t!("plugins.form_selection_changed")
                } else {
                    t!("plugins.form_retry")
                }))
            })
            .when_some(
                self.result
                    .as_ref()
                    .and_then(|result| result.message.as_deref()),
                |panel, message| panel.child(status(message.to_owned())),
            )
            .when(self.result.is_none() && self.error.is_none(), |panel| {
                panel.child(status(t!("plugins.form_preview_pending")))
            })
            .child(
                div()
                    .id("plugin-rename-preview-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(self.originals.iter().zip(rows).map(|(old, row)| {
                        let note = match row.issue {
                            Some(Issue::Invalid) => Some(t!("plugins.form_invalid_name")),
                            Some(Issue::Conflict) => Some(t!("plugins.form_name_conflict")),
                            Some(Issue::Unchanged) => Some(t!("plugins.form_name_unchanged")),
                            None => None,
                        };
                        let next = row.name.as_deref().filter(|name| {
                            super::super::ui::plain_text(name, 255, false).is_some()
                        });
                        div()
                            .flex()
                            .flex_col()
                            .gap(theme::s_4())
                            .py(theme::s_8())
                            .border_b_1()
                            .border_color(theme::line())
                            .child(
                                div()
                                    .text_color(theme::text_muted())
                                    .truncate()
                                    .child(old.clone()),
                            )
                            .child(div().truncate().child(format!("→ {}", next.unwrap_or("—"))))
                            .when_some(note, |line, note| line.child(status(note)))
                    })),
            )
            .into_any_element()
    }
}

pub(super) struct Draft {
    pub values: BTreeMap<String, Value>,
    pub invalid: BTreeMap<String, String>,
}

impl Draft {
    pub(super) fn new(values: BTreeMap<String, Value>) -> Self {
        Self {
            values,
            invalid: BTreeMap::new(),
        }
    }

    pub(super) fn valid(&self, plugin: &Installed) -> bool {
        !plugin
            .manifest
            .settings
            .iter()
            .any(|setting| self.invalid.contains_key(&setting.id) && setting.visible(&self.values))
    }
}

#[derive(Clone)]
pub(super) enum Destination {
    Saved(String),
    Draft(Entity<Draft>),
}

impl Destination {
    pub(super) fn set(&self, id: &str, value: Value, cx: &mut App) {
        match self {
            Self::Saved(plugin) => set_option(plugin, id, value, cx),
            Self::Draft(draft) => {
                draft.update(cx, |draft, cx| {
                    draft.invalid.remove(id);
                    draft.values.insert(id.to_owned(), value);
                    cx.notify();
                });
            }
        }
    }

    pub(super) fn invalid(&self, id: &str, text: String, cx: &mut App) {
        if let Self::Draft(draft) = self {
            draft.update(cx, |draft, cx| {
                draft.invalid.insert(id.to_owned(), text);
                cx.notify();
            });
        }
    }
}
