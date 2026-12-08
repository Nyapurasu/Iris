use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, Subscription, Window, div,
    prelude::*,
};
use rust_i18n::t;
use std::path::{Path, PathBuf};

use crate::archive_tools::folder_name_for;
use crate::components::{Button, Dialog, DialogButtons};
use crate::net_dialog::{field, label};
use crate::text_input::{InputEvent, TextInput};
use crate::theme;

pub(super) struct Destination {
    selected: bool,
    input: Entity<TextInput>,
    focus: FocusHandle,
    _input_events: Subscription,
}

impl EventEmitter<Option<PathBuf>> for Destination {}

impl Destination {
    pub(super) fn new(
        archive: &Path,
        selected: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = archive.file_name().unwrap_or_default().to_string_lossy();
        let suggested = archive.with_file_name(folder_name_for(&name));
        let input = cx.new(|cx| {
            let mut input = TextInput::new("", cx);
            input.set_text(suggested.to_string_lossy().into_owned(), cx);
            input
        });
        let events = cx.subscribe(&input, |this, _, event, cx| match event {
            InputEvent::Confirm => this.submit(cx),
            InputEvent::Cancel => cx.emit(None),
            InputEvent::Changed => cx.notify(),
        });
        window.focus(&input.focus_handle(cx), cx);
        Self {
            selected,
            input,
            focus: cx.focus_handle(),
            _input_events: events,
        }
    }

    fn submit(&self, cx: &mut Context<Self>) {
        let path = Path::new(self.input.read(cx).text().trim());
        if path.is_absolute() {
            cx.emit(Some(path.to_owned()));
        }
    }

    fn browse(&self, window: &mut Window, cx: &mut Context<Self>) {
        let choice = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t!("archive.destination").into_owned().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = choice.await
                && let Some(path) = paths.first()
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.input.update(cx, |input, cx| {
                        input.set_text(path.to_string_lossy().into_owned(), cx)
                    });
                    window.focus(&this.input.focus_handle(cx), cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

impl Render for Destination {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let valid = Path::new(self.input.read(cx).text().trim()).is_absolute();
        let dialog = cx.weak_entity();
        Dialog::new(
            "archive-destination",
            if self.selected {
                t!("archive.extract_selected")
            } else {
                t!("archive.extract_all")
            }
            .into_owned(),
        )
        .focus_scope(&self.focus)
        .width(crate::components::DialogWidth::Form)
        .on_cancel(move |_, cx| {
            let _ = dialog.update(cx, |_, cx| cx.emit(None));
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(theme::s_4())
                .child(label(t!("archive.destination").into_owned()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(field(&self.input, window, cx)),
                        )
                        .child(
                            Button::new("archive-browse", t!("settings.browse").into_owned())
                                .key_stop()
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.browse(window, cx)
                                })),
                        ),
                ),
        )
        .when(crate::a11y::active(), |d| {
            d.child(crate::a11y::end_label_scope())
        })
        .buttons(DialogButtons::new(
            Button::new(
                "archive-destination-cancel",
                t!("confirm.cancel").into_owned(),
            )
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(None))),
            Button::new("archive-destination-extract", t!("op.extract").into_owned())
                .disabled(!valid)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.submit(cx))),
        ))
    }
}
