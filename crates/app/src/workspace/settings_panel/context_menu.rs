//! Settings › Context menu: which entries the folder's menu shows and in what order, and the
//! extra "Open with" programs (`menuprefs.rs` draws them). The page's own state is the box a
//! program's path is typed into.

use gpui::{AnyElement, Context, Entity, Window};

use super::{Page, SettingsPanel};
use crate::settings::SettingsStore;
use crate::text_input::{InputEvent, TextInput};

pub(super) fn draw(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> Vec<AnyElement> {
    let mut rows = super::super::menuprefs::menu_section(
        p.s,
        &p.panel.app_input,
        &p.panel.menu_fields,
        p.window,
        cx,
    );
    rows.insert(
        0,
        super::rows::card(
            crate::assets::Icon::Settings,
            rust_i18n::t!("settings.expand_more_options"),
            Some(rust_i18n::t!("settings.expand_more_options_desc")),
            super::rows::switch("expand-more-options", p.s.expand_more_options, |s| {
                s.expand_more_options = !s.expand_more_options;
            }),
        ),
    );
    rows
}

impl SettingsPanel {
    /// New app path field. Enter adds it (quotes from Explorer's "Copy as path" are stripped), Esc cancels.
    pub(super) fn on_app_input(
        &mut self,
        input: &Entity<TextInput>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event == InputEvent::Changed {
            return;
        }
        if *event == InputEvent::Confirm {
            let text = input.read(cx).committed_text();
            let text = text.trim().trim_matches('"').trim().to_string();
            if !text.is_empty() {
                let exe = std::path::PathBuf::from(text);
                input.update(cx, |input, cx| input.set_text("", cx));
                SettingsStore::global(cx).update(cx, |store, cx| {
                    store.update(
                        |st| {
                            if !st.open_with_extra.contains(&exe) {
                                st.open_with_extra.push(exe);
                            }
                        },
                        cx,
                    );
                });
            }
        }
        window.focus(&self.focus, cx);
    }
}
