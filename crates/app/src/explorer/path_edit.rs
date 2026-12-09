//! Typing in the path bar: starting and ending the edit, going to what was typed (or running it
//! as a command in the folder), and which text box has the keyboard.

use rust_i18n::t;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, Context, Entity, FocusHandle, Focusable, Window};

use super::{AppEvent, Explorer, FocusPathBar, TypingIn, spawn_thread};
use crate::text_input::{InputEvent, TextInput};

impl Explorer {
    pub(super) fn on_path_event(
        &mut self,
        _: &Entity<TextInput>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Cancel) && self.quick_look.open {
            self.escape(&super::Escape, window, cx);
            return;
        }
        if matches!(event, InputEvent::Changed) && self.quick_look.target.is_some() {
            self.close_quick_look(cx);
        }
        self.on_address_event(event, window, cx);
    }

    pub(crate) fn focus_path_bar(
        &mut self,
        _: &FocusPathBar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_edit_path(window, cx);
    }

    /// Ctrl+L (or F6) on the Home page shown over this pane, whose focus is `home`: edits Home's
    /// path bar (#479). Enter goes where was typed, Esc back to the page.
    pub(crate) fn edit_path_on_home(
        &mut self,
        home: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.path_bar.home = Some(home);
        self.start_edit_path(window, cx);
    }

    pub(super) fn start_edit_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Home is no folder: its box starts empty rather than with the folder under it.
        let text = if !self.path_bar.on_home() && !self.query.is_empty() {
            self.query.clone()
        } else {
            self.display_path()
                .filter(|_| !self.path_bar.on_home())
                .map_or_default(|p| p.display().to_string())
        };
        self.edit_address(text, window, cx);
        if !self.top_row.address_formats.is_empty() {
            self.refresh_address(window, cx);
        }
    }

    pub(super) fn edit_address(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_suggestions();
        self.path_bar.close_bookmark();
        self.path_bar.editing = true;
        self.top_row.format_bar.close();
        let (formats, text) = iris_core::index_query::split_file_formats(&text);
        self.top_row.address_formats = formats;
        self.path_bar.begin_edit(text, cx);

        cx.emit(super::ExplorerEvent::AddressTabs);
        let focus = self.path_bar.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Click elsewhere (empty title bar, sidebar): end path editing without navigating, and release
    /// filter box focus back to the list, same as clicking the content. The filter text stays.
    /// The path bar or the search box, when the keyboard is in one of them.
    pub(crate) fn typing_in(&self, window: &Window, cx: &App) -> Option<TypingIn> {
        if self.path_bar.editing
            && self
                .path_bar
                .input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            Some(TypingIn::PathBar)
        } else {
            None
        }
    }

    /// The search panel under the box has the keyboard.
    pub(crate) fn panel_held(&self, window: &Window) -> bool {
        self.panel.focus.is_focused(window)
    }

    /// Something over the list owns Tab: Quick Look, or an open menu or rename.
    pub(crate) const fn list_keeps_tab(&self) -> bool {
        self.quick_look.open
            || self.context_menu.open.is_some()
            || self.renaming.is_some()
            || self.batch_rename.is_some()
    }

    pub(crate) fn cancel_path_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.path_bar.editing {
            self.stop_edit_path(window, cx);
        }
    }

    pub(super) fn stop_edit_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.path_bar.editing = false;
        self.top_row.address_formats.clear();
        self.top_row.format_bar.close();
        self.cancel_search_draft(cx);
        self.clear_dropdown();
        self.clear_suggestions();
        self.path_bar_done(window, cx);
        cx.notify();
    }

    pub(crate) fn open_typed_location(&mut self, target: PathBuf, cx: &mut Context<Self>) {
        if self.locked_elsewhere(&target) {
            self.locked_nav(target, Vec::new(), cx);
        } else {
            self.open_from_path_bar(target, cx);
        }
    }

    pub(super) fn run_in_current_folder(&mut self, command: String, cx: &mut Context<Self>) {
        let Some(dir) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        let shell = Arc::clone(&self.services.shell);
        let tx = self.events_tx.clone();
        spawn_thread("run-command", move || {
            if let Err(e) = shell.run_in(&command, &dir) {
                let program = command
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let _ = tx.send(AppEvent::Notice(Err(t!(
                    "error.command_failed",
                    name = program,
                    error = e
                )
                .into_owned())));
            }
        });
        cx.notify();
    }
}
