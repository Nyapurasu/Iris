//! Archive commands use the same context menu entries and selection as folders.
use gpui::{Context, Window};
use rust_i18n::t;

use super::ListAction;
use crate::explorer::menu::{MenuCommand, MenuEntry, decorate, item, item_if, lab};
use crate::explorer::{Explorer, SelectAll};

impl Explorer {
    pub(crate) fn archive_context_entries(&self, cx: &mut Context<Self>) -> Option<Vec<MenuEntry>> {
        let location = self.archive_location.as_ref()?;
        use MenuCommand as C;
        let mut entries = Vec::new();
        if !self.selection.is_empty() {
            if self.selection.len() == 1 {
                entries.push(item(lab("open", t!("menu.open")), Some("Enter"), C::Open));
            }
            entries.push(item(
                lab("extract", t!("archive.extract_selected")),
                None,
                C::ArchiveExtractSelected,
            ));
            entries.push(MenuEntry::Separator);
            entries.push(item(lab("copy", t!("menu.copy")), Some("Ctrl+C"), C::Copy));
            entries.push(item(
                lab("delete", t!("menu.delete")),
                None,
                C::ArchiveDelete,
            ));
            entries.push(item(
                lab("copy_relative_path", t!("menu.copy_relative_path")),
                None,
                C::CopyRelativePath,
            ));
        } else {
            entries.push(self.view_submenu());
            entries.push(self.sort_submenu());
            entries.push(item(
                lab("refresh", t!("menu.refresh")),
                Some("F5"),
                C::Refresh,
            ));
            entries.push(item(lab("test", t!("archive.test")), None, C::ArchiveTest));
        }
        if location.can_add(cx) {
            entries.push(item_if(
                self.services.shell.clipboard_has_files(),
                lab("paste", t!("menu.paste")),
                Some("Ctrl+V"),
                C::Paste,
            ));
        }
        entries.push(item_if(
            self.list_len() > 0,
            lab("select_all", t!("menu.select_all")),
            Some("Ctrl+A"),
            C::ArchiveSelectAll,
        ));
        decorate(&mut entries);
        Some(entries)
    }

    pub(crate) fn run_archive_command(
        &mut self,
        command: &MenuCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use MenuCommand as C;
        let action = match command {
            C::Open => {
                if let Some(ix) = self.current_cursor() {
                    self.open_index(ix, cx);
                }
                return true;
            }
            C::ArchiveSelectAll => {
                self.select_all(&SelectAll, window, cx);
                return true;
            }
            C::Copy => ListAction::Copy,
            C::Paste => ListAction::Paste,
            C::ArchiveDelete => ListAction::Delete,
            C::ArchiveExtractSelected => ListAction::Extract,
            C::ArchiveTest => ListAction::Test,
            C::CopyRelativePath => ListAction::CopyPaths,
            C::Refresh => ListAction::Refresh,
            _ => return false,
        };
        cx.emit(action);
        true
    }
}
