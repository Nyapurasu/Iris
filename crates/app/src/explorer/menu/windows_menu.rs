//! The Windows menu under "Show more options": asked for from the menu host as the menu opens,
//! put in place when it comes, its commands pinned to the top, and its items run.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use gpui::{Context, Pixels, Point, Window};
use rust_i18n::t;

use super::{
    ContextMenu, MenuCommand, MenuEntry, MenuItem, ShellMenuEvent, error_line, next_request,
    placeholder,
};
use crate::explorer::{AppEvent, Explorer, spawn_thread};
use crate::media::MenuIcon;
use crate::settings::SettingsStore;
use crate::shell::{MenuHandler, ShellMenu, ShellMenuEntry};

/// Windows Terminal's "Open in Terminal" (its packaged command's class id): the same as Iris's
/// own row (#735).
const WINDOWS_TERMINAL: &str = "{9F156763-7844-4DC4-B2B1-901F640F5155}";
const WINDOWS_FILE_FAVORITES: &[&str] = &[
    "pintohomefile",
    "unpinfromhomefile",
    "{B455F46E-E4AF-4035-B0A4-CF18D2F6F28E}",
    "{D1BBB611-641B-4B9C-9A7F-030E0CB6845E}",
];

fn has_iris_terminal(entries: &[MenuEntry]) -> bool {
    entries.iter().any(
        |entry| matches!(entry, MenuEntry::Item(item) if item.command == MenuCommand::OpenTerminal),
    )
}

fn is_system_terminal(entry: &MenuEntry) -> bool {
    matches!(entry, MenuEntry::Item(item) if item.verb.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(WINDOWS_TERMINAL)))
}

fn has_iris_file_favorite(entries: &[MenuEntry]) -> bool {
    entries.iter().any(|entry| {
        matches!(entry, MenuEntry::Item(item) if matches!(item.command, MenuCommand::SetFileFavorite(_)))
    })
}

fn is_system_file_favorite(entry: &MenuEntry) -> bool {
    matches!(entry, MenuEntry::Item(item) if item.verb.as_deref().is_some_and(|name| {
        WINDOWS_FILE_FAVORITES.iter().any(|verb| name.eq_ignore_ascii_case(verb))
    }))
}

impl ContextMenu {
    /// Places pinned Windows commands directly above "Show more options", in pin order, skipping
    /// ones
    /// not in this menu. Previously placed rows are removed first, so calling again after a pin
    /// change
    /// is enough. Open submenus and the highlighted row shift accordingly.
    /// Pinned rows drawn ahead (`coming`) whose source turned out not to have them: no longer
    /// drawn, and a click waiting on one is dropped.
    pub(super) fn drop_coming(&mut self, keys: &[String]) {
        self.coming.retain(|k| !keys.contains(k));
        if self.pending.as_ref().is_some_and(|p| keys.contains(p)) {
            self.pending = None;
        }
    }

    /// Puts the host's own "Send to" under "Show more options" in place of Windows', once both
    /// are in. Its rows run in their own menu (their session), like a pinned command's.
    pub(super) fn apply_send_to(&mut self) {
        let Some((label, targets)) = &self.send_to else {
            return;
        };
        let Some(children) = shell_rows_mut(
            self.expanded,
            self.shell_slot,
            &mut self.entries,
            &mut self.source,
        ) else {
            return;
        };
        for entry in children.iter_mut() {
            if let MenuEntry::Submenu {
                label: l,
                children: c,
                lazy,
                ..
            } = entry
                && l == label
            {
                c.clone_from(targets);
                *lazy = None;
            }
        }
    }

    /// The Windows menu's rows as read: the ones under "More options", or with the items
    /// expanded into the main menu, the copy kept aside that its rows are drawn from.
    pub(super) fn shell_children(&self) -> Option<&Vec<MenuEntry>> {
        let slot = self.shell_slot?;
        if self.expanded {
            return Some(&self.source);
        }
        match self.entries.get(slot) {
            Some(MenuEntry::Submenu { children, .. }) => Some(children),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn more_options_command(&self, label: &str) -> Option<MenuCommand> {
        self.shell_children()?.iter().find_map(|entry| match entry {
            MenuEntry::Item(item) if item.label.as_ref() == label => Some(item.command),
            _ => None,
        })
    }

    /// [`Self::shell_children`], to change.
    pub(super) fn shell_children_mut(&mut self) -> Option<&mut Vec<MenuEntry>> {
        shell_rows_mut(
            self.expanded,
            self.shell_slot,
            &mut self.entries,
            &mut self.source,
        )
    }

    /// Puts the Windows menu's items into the main menu in place of the "More options" row: empty
    /// rows hold their place (`rows` of them, as many as last time) until they are read. Called
    /// once, as the menu is made, with its request already asked for.
    pub(super) fn expand(&mut self, rows: usize, tip: bool) {
        let Some(slot) = self.shell_slot else {
            return;
        };
        self.expanded = true;
        self.loading_rows = rows.max(1);
        self.pin_tip = tip;
        // The one row of the submenu stands for the whole block until the block is built.
        self.entries[slot] = placeholder(String::new());
        self.inline_len = 1;
        self.refresh_inline();
    }

    /// The kind of target, for how many rows its items had last time.
    pub(super) fn target_kind(&self) -> &'static str {
        if self.targets.is_empty() {
            "background"
        } else if self.targets.iter().all(|(_, is_dir)| *is_dir) {
            "folder"
        } else {
            "file"
        }
    }

    /// While expanded: how many rows of the main menu the items take, separators aside.
    pub(super) fn inline_count(&self) -> usize {
        let Some(slot) = self.shell_slot else {
            return 0;
        };
        self.entries
            .iter()
            .skip(slot)
            .take(self.inline_len)
            .filter(|e| !matches!(e, MenuEntry::Separator))
            .count()
    }

    /// What the block of the items in the main menu holds now: empty rows while they are read,
    /// then the rows of `source` without the ones pinned to the top.
    fn inline_rows(&self) -> Vec<MenuEntry> {
        if self.shell_request.is_some() {
            return (0..self.loading_rows)
                .map(|ix| {
                    placeholder(if ix == 0 {
                        t!("menu.loading").into_owned()
                    } else {
                        String::new()
                    })
                })
                .collect();
        }
        let mut rows: Vec<MenuEntry> = Vec::new();
        for entry in &self.source {
            if is_no_others(entry) {
                continue;
            }
            // Hide only the actual row brought to the top, even with duplicate display names.
            if entry_pin(entry).is_some_and(|key| {
                self.pinned_keys.iter().any(|k| {
                    crate::menu_names::matches_pin(key, k)
                        && find_pinned_as(
                            &self.source,
                            k,
                            self.pin_verbs.get(k).map(String::as_str),
                        )
                        .is_some_and(|p| std::ptr::eq(entry, p))
                })
            }) {
                continue;
            }
            // No leading line, and no two in a row.
            if matches!(entry, MenuEntry::Separator)
                && rows
                    .last()
                    .is_none_or(|r| matches!(r, MenuEntry::Separator))
            {
                continue;
            }
            rows.push(entry.clone());
        }
        if matches!(rows.last(), Some(MenuEntry::Separator)) {
            rows.pop();
        }
        rows
    }

    /// Whether entry `ix` of the main menu is the line above the items there while there are none:
    /// the line below them, or the menu's end, comes right after it, so it isn't drawn.
    pub(super) fn is_idle_line(&self, ix: usize) -> bool {
        let is_line = |entry: &MenuEntry| matches!(entry, MenuEntry::Separator);
        self.expanded
            && self.inline_len == 0
            && self.shell_slot == Some(ix + 1)
            && self.entries.get(ix).is_some_and(is_line)
            && self.entries.get(ix + 1).is_none_or(is_line)
    }

    /// While expanded: makes the block of the items in the main menu follow `source` (they came
    /// in, a submenu filled, a pin changed). Open submenus and the highlight stay on their rows
    /// (by name), and the rows below move with the block.
    pub(super) fn refresh_inline(&mut self) {
        if !self.expanded {
            return;
        }
        let Some(slot) = self.shell_slot else {
            return;
        };
        let mut rows = self.inline_rows();
        let old_len = self.inline_len;
        let old_end = (slot + old_len).min(self.entries.len());
        // Two rows of a menu never share an access key: the items give up the ones Iris's rows
        // have, as rows added to a menu do (`access::add_rows`).
        let taken: Vec<char> = self.entries[..slot]
            .iter()
            .chain(&self.entries[old_end..])
            .filter_map(access_key)
            .collect();
        for row in &mut rows {
            if access_key(row).is_some_and(|key| taken.contains(&key)) {
                match row {
                    MenuEntry::Item(item) => item.access = None,
                    MenuEntry::Submenu { access, .. } => *access = None,
                    MenuEntry::Actions(_) | MenuEntry::Separator => {}
                }
            }
        }
        let name = |e: &MenuEntry| match e {
            MenuEntry::Item(i) => i.label.to_string(),
            MenuEntry::Submenu { label, .. } => label.to_string(),
            MenuEntry::Actions(_) | MenuEntry::Separator => String::new(),
        };
        let before: Vec<String> = self.entries[slot..old_end].iter().map(name).collect();
        let after: Vec<String> = rows.iter().map(name).collect();
        let new_len = rows.len();
        self.entries.splice(slot..old_end, rows);
        self.inline_len = new_len;
        // Where a row now is; `None` for one that went away.
        let shift = |ix: usize| {
            if ix < slot {
                Some(ix)
            } else if ix >= old_end {
                Some(ix + new_len - (old_end - slot))
            } else {
                let key = before.get(ix - slot).filter(|k| !k.is_empty())?;
                after.iter().position(|k| k == key).map(|at| slot + at)
            }
        };
        if let Some(&first) = self.open.first() {
            if let Some(first) = shift(first) {
                self.open[0] = first;
            } else {
                self.open.clear();
                self.highlighted = None;
            }
        } else {
            self.highlighted = self.highlighted.and_then(shift);
        }
    }

    /// Where the row named `label` of the items is in the main menu (expanded).
    pub(super) fn inline_position(&self, label: &str) -> Option<usize> {
        let slot = self.shell_slot?;
        self.entries
            .iter()
            .enumerate()
            .skip(slot)
            .take(self.inline_len)
            .find_map(|(ix, e)| match e {
                MenuEntry::Item(i) if &*i.label == label => Some(ix),
                MenuEntry::Submenu { label: l, .. } if &**l == label => Some(ix),
                _ => None,
            })
    }

    pub(super) fn sync_pinned(&mut self, pinned: &[String], cx: &mut gpui::App) {
        self.pin_verbs
            .clone_from(&SettingsStore::global(cx).read(cx).settings.menu_pin_verbs);
        let Some(slot) = self.shell_slot else {
            return;
        };
        let start = slot - self.pinned_rows;
        let whole_in = self.shell_session.is_some() && !self.whole_partial;
        let own_terminal = has_iris_terminal(&self.entries);
        let own_file_favorite = has_iris_file_favorite(&self.entries);
        let mut found: Vec<MenuEntry> = Vec::new();
        if self.expanded {
            self.pinned_keys = pinned.to_vec();
        }
        if let Some(children) = self.shell_children() {
            // From the whole Windows menu once it's in, until then from the sources read on
            // their own, and for the ones known to be coming, their row ahead of them. A pinned
            // submenu comes whole, its rows filled the same way as under "More options" (#88).
            for key in pinned {
                let verb = self.pin_verbs.get(key).map(String::as_str);
                if let Some(entry) = find_pinned_as(children, key, verb).or_else(|| {
                    self.parts
                        .iter()
                        .find_map(|(_, entries)| find_pinned_as(entries, key, verb))
                }) {
                    if own_terminal && is_system_terminal(entry)
                        || own_file_favorite && is_system_file_favorite(entry)
                    {
                        continue;
                    }
                    remember_pin(key, entry);
                    found.push(entry.clone());
                } else if !whole_in
                    && let Some(ix) = self.coming.iter().position(|k| k == key)
                    && let Some(row) = coming_row(key, ix)
                {
                    found.push(row);
                } else if whole_in
                    && !self.absent_pins.contains(key)
                    && let Some(mut row) = coming_row(key, usize::MAX)
                {
                    // Keep the position so late shell replies never shift a target
                    // under the pointer. A missing command cannot be invoked.
                    match &mut row {
                        MenuEntry::Item(item) => item.enabled = false,
                        MenuEntry::Submenu { enabled, .. } => *enabled = false,
                        _ => {}
                    }
                    found.push(row);
                }
            }
        }
        // The pinned rows before, by key, so an open pinned submenu or the highlight stays on
        // its row.
        let before: Vec<Option<String>> = self.entries[start..slot]
            .iter()
            .map(|e| entry_pin(e).map(str::to_owned))
            .collect();
        let after: Vec<Option<String>> = found
            .iter()
            .map(|e| entry_pin(e).map(str::to_owned))
            .collect();
        let added = found.len();
        self.entries.splice(start..slot, found);
        let new_slot = start + added;
        // Where a row now is; `None` for a pinned row that went away.
        let shift = |ix: usize| {
            if ix >= slot {
                Some(ix + new_slot - slot)
            } else if ix >= start {
                let key = before.get(ix - start).cloned().flatten();
                key.and_then(|key| after.iter().position(|k| k.as_ref() == Some(&key)))
                    .map(|at| start + at)
            } else {
                Some(ix)
            }
        };
        if let Some(&first) = self.open.first() {
            if let Some(first) = shift(first) {
                self.open[0] = first;
            } else {
                // Its pinned submenu went away: closed.
                self.open.clear();
                self.highlighted = Some(start);
            }
        } else {
            // Highlight was on a pinned row that went away: on the first pinned row (or "Show
            // more options").
            self.highlighted = self.highlighted.map(|ix| shift(ix).unwrap_or(start));
        }
        self.shell_slot = Some(new_slot);
        self.pinned_rows = added;
        // The keyboard went into a pinned submenu while it still showed "Loading…": its first
        // row once it has one.
        if self.keyboard
            && self.highlighted.is_none()
            && self.open.len() == 1
            && (start..new_slot).contains(&self.open[0])
        {
            self.highlighted = self.level(1).iter().position(MenuEntry::selectable);
        }
        self.refresh_inline();
    }
}

impl Explorer {
    /// Asks the menu process for the Windows context menu as soon as the menu opens; "Show more
    /// options"
    /// shows "Loading..." until then. If prefetch is off, it's read when the submenu is opened.
    pub(super) fn ensure_shell_menu(&mut self) {
        let Some(mut menu) = self.context_menu.open.take() else {
            return;
        };
        let opened = menu.shell_slot.is_some() && menu.open.first() == menu.shell_slot.as_ref();
        if opened && menu.shell_request.is_none() && menu.shell_session.is_none() {
            self.request_shell_menu(&mut menu);
        }
        self.context_menu.open = Some(menu);
    }

    /// Requests the menu for the selected items, or the folder background menu for empty space,
    /// and beside it the packaged apps' commands for them (#809).
    pub(super) fn request_shell_menu(&self, menu: &mut ContextMenu) {
        let Some((paths, background)) = self.menu_paths(menu) else {
            return;
        };
        let extended = menu.extended;
        let request = next_request();
        menu.shell_request = Some(request);
        self.request_packaged(&paths, background, extended, request);
        let shell = Arc::clone(&self.services.shell);
        let tx = self.events_tx.clone();
        spawn_thread("more-options", move || {
            let started = Instant::now();
            let result = shell.shell_menu(&paths, background, extended);
            // What is blocked for File Explorer stays out here too (#731).
            let result = result.map(|mut whole| {
                let blocked = shell.blocked_shell_extensions();
                whole.entries = without_blocked(whole.entries, &blocked);
                whole
            });
            // What a slow menu was waiting on can be named from the log (#278).
            if let Ok(menu) = &result {
                let names: Vec<&str> = menu.filling.iter().map(|(_, l)| l.as_str()).collect();
                log::info!(
                    "more options: {} ms{}{}",
                    started.elapsed().as_millis(),
                    if menu.partial { ", partly read" } else { "" },
                    if names.is_empty() {
                        String::new()
                    } else {
                        format!(", filling after: {}", names.join(", "))
                    }
                );
            }
            let _ = tx.send(AppEvent::ShellMenu(ShellMenuEvent::Whole {
                request,
                result,
            }));
        });
    }

    /// Windows menu is ready: if it's still the same menu (not closed or replaced), put it under
    /// "Show
    /// more options"; otherwise release it.
    pub(in crate::explorer) fn handle_shell_menu(
        &mut self,
        request: u64,
        result: Result<ShellMenu, crate::shell::ShellError>,
        cx: &mut Context<Self>,
    ) {
        let Some(menu) = self
            .context_menu
            .open
            .as_mut()
            .filter(|m| m.shell_request == Some(request))
        else {
            if let Ok(shell_menu) = result {
                self.services.shell.release_shell_menu(shell_menu.session);
            }
            return;
        };
        menu.shell_request = None;
        menu.whole_request = Some(request);
        // Expanded into the main menu there is no "More options" to end with it: the strip at
        // the top says it instead.
        let hint = !menu.expanded && !SettingsStore::global(cx).read(cx).settings.pin_hint_seen;
        let mut filling = Vec::new();
        let children = match result {
            Ok(shell_menu) => {
                filling = shell_menu.filling.iter().map(|(ix, _)| *ix).collect();
                menu.left_filling.clone_from(&filling);
                menu.shell_session = Some(shell_menu.session);
                menu.whole_partial = shell_menu.partial;
                let entries: Vec<MenuEntry> = without_duplicates(
                    shell_menu.entries,
                    &menu.entries,
                    &SettingsStore::global(cx).read(cx).settings.menu_pinned,
                )
                .into_iter()
                .map(|e| MenuEntry::from_shell_in(e, &[], None))
                .collect();
                if entries.is_empty() {
                    vec![no_others()]
                } else if hint {
                    // Once: what the pins next to the commands do.
                    menu.pin_hint = true;
                    let mut entries = entries;
                    entries.extend([MenuEntry::Separator, placeholder(t!("menu.pin_hint"))]);
                    entries
                } else {
                    entries
                }
            }
            Err(e) => vec![error_line(t!("menu.load_failed", error = e))],
        };
        if let Some(c) = menu.shell_children_mut() {
            *c = children;
        }
        menu.add_packaged();
        menu.apply_send_to();
        if let Some(rows) = menu.shell_children() {
            super::SeenMenu::note(rows, cx);
        }
        let pinned = SettingsStore::global(cx)
            .read(cx)
            .settings
            .menu_pinned
            .clone();
        menu.sync_pinned(&pinned, cx);
        let slot = menu.shell_slot;
        // What the items came to, for the empty rows that hold their place next time.
        let learned = menu
            .expanded
            .then(|| (menu.target_kind(), menu.inline_count()));
        if let Some((kind, count)) = learned {
            remember_rows(kind, count, cx);
        }
        self.run_pending_pin(cx);
        let Some(menu) = self.context_menu.open.as_mut() else {
            return;
        };
        // Keyboard already entered "Show more options" while it held only the disabled "Loading..."
        // row:
        // select the first item.
        if !menu.expanded
            && menu.open.len() == 1
            && menu.open.first() == slot.as_ref()
            && menu.highlighted.is_none()
            && menu.keyboard
        {
            menu.highlighted = menu.level(1).iter().position(MenuEntry::selectable);
        }
        cx.notify();
        if let Some(menu) = self.context_menu.open.as_ref() {
            self.learn_pin_owners(menu, request, cx);
        }
        self.fill_lazy_for_pins(cx);
        self.fill_left_filling(&filling);
    }

    /// A pinned row clicked before its source answered: runs it now that it is in, or forgets it
    /// once the whole Windows menu has come without it.
    pub(super) fn run_pending_pin(&mut self, cx: &mut Context<Self>) {
        let Some(menu) = self.context_menu.open.as_mut() else {
            return;
        };
        let Some(key) = menu.pending.clone() else {
            return;
        };
        let real = menu.entries.iter().find_map(|e| match e {
            MenuEntry::Item(i)
                if i.pin.as_deref() == Some(key.as_str())
                    && !matches!(i.command, MenuCommand::PinPending(_)) =>
            {
                Some((i.command, i.enabled))
            }
            _ => None,
        });
        match real {
            Some((command, enabled)) => {
                menu.pending = None;
                let Some(owner) = menu.owner.filter(|_| enabled) else {
                    return;
                };
                let this = cx.entity();
                cx.defer(move |cx| {
                    let _ = owner.update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| this.run_menu_command(command, window, cx));
                    });
                });
            }
            None if menu.shell_request.is_none() && !menu.whole_partial => menu.pending = None,
            None => {}
        }
    }

    /// Pins or unpins a Windows command (pin icon on rows in "Show more options"); an open menu
    /// updates immediately.
    #[cfg(test)]
    pub(crate) fn toggle_shell_pin(&mut self, key: &str, cx: &mut Context<Self>) {
        self.toggle_pin_verb(key, None, cx);
    }

    pub(super) fn toggle_pin_verb(
        &mut self,
        key: &str,
        verb: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let key = key.to_string();
        let mut added = true;
        let pinned = SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |s| {
                    if let Some(at) = s.menu_pinned.iter().position(|k| *k == key) {
                        if let Some(v) = verb
                            && s.menu_pin_verbs
                                .get(&key)
                                .is_some_and(|old| !old.eq_ignore_ascii_case(v))
                        {
                            s.menu_pin_verbs.insert(key.clone(), v.to_owned());
                            s.menu_pin_owners.remove(&key);
                            s.menu_pin_seen.remove(&key);
                            return;
                        }
                        added = false;
                        s.menu_pin_verbs.remove(&key);
                        s.menu_pinned.remove(at);
                        s.menu_pin_seen.remove(&key);
                        if let Some(owner) = s.menu_pin_owners.remove(&key)
                            && !s.menu_pin_owners.values().any(|o| *o == owner)
                        {
                            s.menu_pin_types.remove(&owner);
                        }
                    } else {
                        if let Some(v) = verb {
                            s.menu_pin_verbs.insert(key.clone(), v.to_owned());
                        }
                        s.menu_pinned.push(key);
                    }
                },
                cx,
            );
            store.settings.menu_pinned.clone()
        });
        if let Some(menu) = self.context_menu.open.as_mut() {
            menu.sync_pinned(&pinned, cx);
        }
        // Pinned from the whole Windows menu, which is in: where it comes from is learned now,
        // so it shows on its own from the very next menu, not the one after.
        if added
            && let Some(menu) = self.context_menu.open.as_ref()
            && let Some(request) = menu.whole_request
        {
            self.learn_pin_owners(menu, request, cx);
        }
        cx.notify();
    }

    /// Runs a Windows menu item on a background STA thread; some commands open windows.
    pub(super) fn invoke_shell_menu(
        &self,
        session: u64,
        id: u32,
        position: Point<Pixels>,
        window: &Window,
        items: Vec<std::path::PathBuf>,
    ) {
        let scale = window.scale_factor();
        let client = (
            (f32::from(position.x) * scale).round() as i32,
            (f32::from(position.y) * scale).round() as i32,
        );
        let shell = Arc::clone(&self.services.shell);
        let tx = self.events_tx.clone();
        let owner = self.owner;
        spawn_thread("shell-command", move || {
            let ran = shell.invoke_shell_menu(session, id, client, owner);
            if let Err(e) = ran {
                let _ = tx.send(AppEvent::Notice(Err(t!(
                    "error.system_menu_failed",
                    error = e
                )
                .into_owned())));
            } else {
                // "Pin to Quick Access" is one of these commands (#1735): read the pins now
                // and once more a moment later, not only when the window is activated.
                let _ = tx.send(AppEvent::ShellCommandDone);
                let _ = tx.send(AppEvent::CloudPinned(items.clone()));
                std::thread::sleep(crate::quick_access::AFTER_COMMAND_AGAIN);
                let _ = tx.send(AppEvent::ShellCommandDone);
                let _ = tx.send(AppEvent::CloudPinned(items));
            }
        });
    }
}

/// The access key of a row, lowercase.
fn access_key(entry: &MenuEntry) -> Option<char> {
    match entry {
        MenuEntry::Item(row) => row.access.map(|a| a.key.to_ascii_lowercase()),
        MenuEntry::Submenu { access, .. } => access.map(|a| a.key.to_ascii_lowercase()),
        MenuEntry::Actions(_) | MenuEntry::Separator => None,
    }
}

/// The rows of the Windows menu, to change, from the fields of a menu: the submenu at `slot`, or
/// `source` when expanded.
pub(super) fn shell_rows_mut<'a>(
    expanded: bool,
    slot: Option<usize>,
    entries: &'a mut [MenuEntry],
    source: &'a mut Vec<MenuEntry>,
) -> Option<&'a mut Vec<MenuEntry>> {
    let slot = slot?;
    if expanded {
        return Some(source);
    }
    match entries.get_mut(slot) {
        Some(MenuEntry::Submenu { children, .. }) => Some(children),
        _ => None,
    }
}

/// Remembers how many rows the expanded items had for this kind of target, if that changed.
fn remember_rows(kind: &'static str, count: usize, cx: &mut Context<Explorer>) {
    let count = u32::try_from(count).unwrap_or(u32::MAX);
    let store = SettingsStore::global(cx);
    if store.read(cx).settings.more_options_rows.get(kind) == Some(&count) {
        return;
    }
    store.update(cx, |store, cx| {
        store.update(
            |s| {
                s.more_options_rows.insert(kind.to_owned(), count);
            },
            cx,
        );
    });
}

/// Windows menu items that only File Explorer itself may run: from any other program Windows
/// answers "access denied" (#344). Files hides them too.
const EXPLORER_ONLY_VERBS: &[&str] = &["unpinfromstartscreen"];

/// Windows titles in languages outside Iris's translation catalog.
const WINDOWS_NEW_LABELS: &[&str] = &["Nuovo", "Nieuw", "Nowy", "Yeni"];

/// Whether `label` is Windows' native "New" submenu (matched against Iris's current UI translation
/// or Windows' standard localized titles).
fn is_windows_new_submenu(label: &str) -> bool {
    let trimmed = label.trim();
    let localized = t!("menu.new");
    if trimmed.eq_ignore_ascii_case(localized.trim()) {
        return true;
    }
    WINDOWS_NEW_LABELS
        .iter()
        .any(|candidate| trimmed.eq_ignore_ascii_case(candidate))
        || [
            "en", "zh-CN", "zh-TW", "ja", "ko", "de", "es", "pt-BR", "fr", "ru",
        ]
        .into_iter()
        .any(|locale| trimmed.eq_ignore_ascii_case(t!("menu.new", locale = locale).trim()))
}

/// Drops items from "Show more options" that Iris's menu already has (open, cut, copy, delete,
/// New, ...), matched by standard Windows verbs like Files does, and the ones only File Explorer
/// may run. Only the top level is filtered.
fn without_duplicates(
    shell: Vec<ShellMenuEntry>,
    ours: &[MenuEntry],
    pinned: &[String],
) -> Vec<ShellMenuEntry> {
    use MenuCommand as C;
    let verbs: Vec<&str> = ours
        .iter()
        // The icon button row holds Iris commands too.
        .flat_map(|e| match e {
            MenuEntry::Item(i) => vec![i.command],
            MenuEntry::Actions(items) => items.iter().map(|i| i.command).collect(),
            _ => Vec::new(),
        })
        .flat_map(|command| match command {
            C::Open => &["open", "explore"][..],
            C::OpenInNewTab => &["opennewtab"][..],
            C::Cut => &["cut"][..],
            C::Copy => &["copy"][..],
            C::Paste => &["paste"][..],
            C::Refresh => &["refresh"][..],
            C::Rename => &["rename"][..],
            C::Delete => &["delete"][..],
            C::CopyPath => &["copyaspath"][..],
            C::Properties => &["properties"][..],
            C::OpenInNewWindow => &["opennewwindow"][..],
            C::OpenTerminal => &[WINDOWS_TERMINAL][..],
            C::SetFileFavorite(_) => WINDOWS_FILE_FAVORITES,
            _ => &[][..],
        })
        .copied()
        .chain(EXPLORER_ONLY_VERBS.iter().copied())
        .collect();
    let classic: Vec<String> = shell
        .iter()
        .filter_map(|e| match e {
            ShellMenuEntry::Item {
                label,
                verb,
                enabled: true,
                ..
            } if !is_class_id(verb.as_deref()) => Some(label.clone()),
            _ => None,
        })
        .collect();
    let mut seen = std::collections::HashSet::new();
    let kept = shell
        .into_iter()
        .filter(|e| match e {
            ShellMenuEntry::Item {
                verb: Some(verb),
                label,
                ..
            } => {
                let duplicate = verbs.iter().any(|v| v.eq_ignore_ascii_case(verb))
                    || (is_class_id(Some(verb)) && classic.iter().any(|l| same_label(l, label)));
                !duplicate && seen.insert((verb.to_ascii_lowercase(), label.trim().to_lowercase()))
            }
            ShellMenuEntry::Submenu {
                label, children, ..
            } => {
                !is_duplicate_submenu(label, children, ours, pinned)
                    && !repeats_rows(label, children, &classic, pinned)
            }
            _ => true,
        })
        .collect();
    crate::shell::tidy_separators(kept)
}

/// Whether a submenu only repeats rows that are beside it, as Bandizip adds its commands both ways
/// (#941): then the rows are enough. Not when something in it is pinned, which is read from it.
pub(super) fn repeats_rows(
    label: &str,
    children: &[ShellMenuEntry],
    rows: &[String],
    pinned: &[String],
) -> bool {
    let mut items = 0;
    let repeated = children.iter().all(|child| match child {
        ShellMenuEntry::Item { label, .. } => {
            items += 1;
            rows.iter().any(|row| same_label(row, label))
        }
        ShellMenuEntry::Submenu { .. } => false,
        ShellMenuEntry::Separator => true,
    });
    let inside = pin_key(&[label, ""]);
    repeated && items > 0 && !pinned.iter().any(|key| key.starts_with(inside.as_str()))
}

/// Whether `verb` is a packaged app's command (its class id, `{...}`).
fn is_class_id(verb: Option<&str>) -> bool {
    verb.is_some_and(|v| v.len() == 38 && v.starts_with('{') && v.ends_with('}'))
}

pub(super) fn is_duplicate_submenu(
    label: &str,
    children: &[ShellMenuEntry],
    ours: &[MenuEntry],
    pinned: &[String],
) -> bool {
    let is_new = is_windows_new_submenu(label) || children.iter().any(|entry| {
        matches!(entry, ShellMenuEntry::Item { verb: Some(verb), .. } if verb.eq_ignore_ascii_case("NewFolder"))
    });
    if !is_new
        || !ours.iter().any(|entry| {
            matches!(
                entry,
                MenuEntry::Submenu {
                    key: Some("new"),
                    ..
                }
            )
        })
    {
        return false;
    }
    let key = pin_key(&[label]);
    let below = format!("{key} › ");
    !pinned
        .iter()
        .any(|pin| *pin == key || pin.starts_with(&below))
}

/// The Windows menu without what is blocked for File Explorer (`Shell Extensions\Blocked`,
/// #731): the rows whose canonical verb is a blocked class id (a packaged app's command), at any
/// level. A submenu left with nothing goes too.
fn without_blocked(entries: Vec<ShellMenuEntry>, blocked: &[String]) -> Vec<ShellMenuEntry> {
    if blocked.is_empty() {
        return entries;
    }
    let kept = entries
        .into_iter()
        .filter_map(|entry| match entry {
            ShellMenuEntry::Item {
                verb: Some(ref verb),
                ..
            } if is_blocked(verb, blocked) => None,
            ShellMenuEntry::Submenu {
                label,
                access,
                enabled,
                icon,
                children,
                lazy,
            } => {
                let had = !children.is_empty();
                let children = without_blocked(children, blocked);
                (!had || !children.is_empty() || lazy.is_some()).then_some(
                    ShellMenuEntry::Submenu {
                        label,
                        access,
                        enabled,
                        icon,
                        children,
                        lazy,
                    },
                )
            }
            other => Some(other),
        })
        .collect();
    crate::shell::tidy_separators(kept)
}

/// Whether two menu texts are the same, case and the spaces around them aside.
fn same_label(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Whether class id `clsid` (`{...}`, any case, with braces or without) is among `blocked`.
fn is_blocked(clsid: &str, blocked: &[String]) -> bool {
    let bare = |s: &str| {
        s.trim()
            .trim_start_matches('{')
            .trim_end_matches('}')
            .to_ascii_lowercase()
    };
    let clsid = bare(clsid);
    clsid.len() == 36 && blocked.iter().any(|b| bare(b) == clsid)
}

/// A command may be registered both as a packaged app and as a classic extension, in which
/// case the verb can differ. A matching caption and bitmap identify that copy of the command.
fn has_command_in(entries: &[MenuEntry], candidate: &MenuItem) -> bool {
    entries.iter().any(|e| match e {
        MenuEntry::Item(item) => {
            item.verb
                .as_deref()
                .zip(candidate.verb.as_deref())
                .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
                || same_label(&item.label, &candidate.label)
                    && item
                        .icon
                        .as_ref()
                        .zip(candidate.icon.as_ref())
                        .is_some_and(|(a, b)| a.same_bitmap(b))
        }
        MenuEntry::Submenu { children, .. } => has_command_in(children, candidate),
        MenuEntry::Actions(_) | MenuEntry::Separator => false,
    })
}

impl ContextMenu {
    /// Puts the packaged apps' commands read on their own (#809) under "More options", once the
    /// whole Windows menu is there: the ones it didn't bring (by class id, or a submenu by its
    /// name), after its rows and before the line about pins.
    pub(super) fn add_packaged(&mut self) {
        self.put_packaged();
        self.refresh_inline();
    }

    fn put_packaged(&mut self) {
        if self.packaged.is_empty() || self.whole_request.is_none() {
            return;
        }
        let hint = self.pin_hint;
        let own_terminal = has_iris_terminal(&self.entries);
        let own_file_favorite = has_iris_file_favorite(&self.entries);
        let Some(children) = shell_rows_mut(
            self.expanded,
            self.shell_slot,
            &mut self.entries,
            &mut self.source,
        ) else {
            return;
        };
        let mut added: Vec<MenuEntry> = Vec::new();
        for (_, rows) in self.packaged.drain(..) {
            for row in rows {
                let there = match &row {
                    MenuEntry::Item(item) => {
                        has_command_in(children, item) || has_classic_row(children, &item.label)
                    }
                    MenuEntry::Submenu {
                        label,
                        children: inside,
                        ..
                    } => {
                        children.iter().any(|c| match c {
                            MenuEntry::Submenu { label: l, .. } => same_label(l, label),
                            _ => false,
                        }) || repeats_classic_rows(inside, children)
                    }
                    MenuEntry::Actions(_) | MenuEntry::Separator => true,
                };
                if !(there
                    || own_terminal && is_system_terminal(&row)
                    || own_file_favorite && is_system_file_favorite(&row))
                {
                    added.push(row);
                }
            }
        }
        if added.is_empty() {
            return;
        }
        // Only "No other options" there: the commands take its place.
        let nothing_else = match children.as_slice() {
            [MenuEntry::Item(only)] => {
                !only.enabled && !only.danger && only.command == MenuCommand::MoreOptions
            }
            _ => false,
        };
        if nothing_else {
            *children = added;
            return;
        }
        let end = if hint {
            children.len().saturating_sub(2)
        } else {
            children.len()
        };
        children.splice(end..end, std::iter::once(MenuEntry::Separator).chain(added));
    }
}

/// The row under "More options" when the other programs add nothing, so that it isn't an empty box.
pub(super) fn no_others() -> MenuEntry {
    placeholder(t!("menu.no_more_options"))
}

fn is_no_others(entry: &MenuEntry) -> bool {
    matches!(entry, MenuEntry::Item(item)
        if !item.enabled
            && item.command == MenuCommand::MoreOptions
            && *item.label == *t!("menu.no_more_options"))
}

/// Whether `row` of the Windows menu is a classic row (not a packaged command) that can be run.
fn is_classic(row: &MenuEntry) -> bool {
    matches!(row, MenuEntry::Item(i) if i.enabled && !is_class_id(i.verb.as_deref()))
}

/// Whether the Windows menu's `rows` have a classic row named `label`: the same program adds its
/// command both ways (#941).
fn has_classic_row(rows: &[MenuEntry], label: &str) -> bool {
    rows.iter().any(|row| match row {
        MenuEntry::Item(i) => is_classic(row) && same_label(&i.label, label),
        _ => false,
    })
}

/// The labels of the classic rows among the Windows menu's `rows`, which [`repeats_rows`] looks
/// for in a submenu filled after the menu came.
pub(super) fn classic_labels(rows: &[MenuEntry]) -> Vec<String> {
    rows.iter()
        .filter_map(|row| match row {
            MenuEntry::Item(i) if is_classic(row) => Some(i.label.to_string()),
            _ => None,
        })
        .collect()
}

/// Whether a packaged app's submenu read on its own only repeats classic rows of the Windows
/// menu (`rows`), as [`repeats_rows`] finds in the whole menu: Bandizip's submenu, which the
/// first menu after Iris starts reads on its own, came at the bottom beside its own rows (#941).
/// One still to be filled, or with a submenu inside, isn't.
fn repeats_classic_rows(submenu: &[MenuEntry], rows: &[MenuEntry]) -> bool {
    let mut items = 0;
    let repeated = submenu.iter().all(|child| match child {
        MenuEntry::Item(item) => {
            items += 1;
            has_classic_row(rows, &item.label)
        }
        MenuEntry::Separator => true,
        MenuEntry::Submenu { .. } | MenuEntry::Actions(_) => false,
    });
    repeated && items > 0
}

impl Explorer {
    /// The packaged apps' commands registered for this kind of item itself (`desktop5:ItemType`
    /// in their manifests, the list kept by the platform), each read on its own beside the whole
    /// Windows menu, which leaves them out (#809); what it has anyway is dropped once it is in
    /// (`add_packaged`). Ones blocked for File Explorer are left out (#731). Background threads:
    /// the menu never waits for them.
    fn request_packaged(&self, paths: &[PathBuf], background: bool, extended: bool, request: u64) {
        let shell = Arc::clone(&self.services.shell);
        let tx = self.events_tx.clone();
        let paths = paths.to_vec();
        spawn_thread("menu-packaged", move || {
            let Some(kind) = shell.shell_menu_kind(&paths, background) else {
                return;
            };
            let blocked = shell.blocked_shell_extensions();
            // Only those registered for this kind of item itself: the ones for every file (`*`)
            // come with the classic menu, and reading them again would only cost time.
            for clsid in shell.packaged_commands_of_type(&kind) {
                if is_blocked(&clsid, &blocked) {
                    continue;
                }
                let (shell, tx, paths) = (Arc::clone(&shell), tx.clone(), paths.clone());
                spawn_thread("menu-packaged-one", move || {
                    let handler = MenuHandler::command(&clsid);
                    let result =
                        shell.shell_menu_handler(&paths, background, extended, &handler, request);
                    let _ = tx.send(AppEvent::ShellMenu(ShellMenuEvent::Packaged {
                        request,
                        clsid,
                        result,
                    }));
                });
            }
        });
    }
}

/// Pin key of a Windows menu item: enclosing submenu names and its own, joined with " › ".
/// Quoted parts of a label (usually a file name, as in `Add to "photos.zip"`) become `…` so the
/// key still matches for other files.
pub(crate) fn pin_key(path: &[&str]) -> String {
    path.iter()
        .map(|label| crate::menu_names::quoted_key(label, true))
        .collect::<Vec<_>>()
        .join(" › ")
}

fn remember_pin(key: &str, entry: &MenuEntry) {
    let label = match entry {
        MenuEntry::Item(item) => &item.label,
        MenuEntry::Submenu { label, .. } => label,
        _ => return,
    };
    let (icon, submenu) = match entry {
        MenuEntry::Item(item) => (item.icon.as_ref().map(MenuIcon::original), false),
        MenuEntry::Submenu { icon, .. } => (icon.as_ref().map(MenuIcon::original), true),
        MenuEntry::Actions(_) | MenuEntry::Separator => return,
    };
    crate::menu_pin_looks::remember(key, icon, submenu, label);
}

/// Whether pinned row `key` was last seen as a whole submenu: drawn ahead as one
/// (`coming_row`), and in the settings preview.
pub(crate) fn pin_is_submenu(key: &str) -> bool {
    crate::menu_pin_looks::is_submenu(key)
}

/// The row of a pinned command known to show, before its source answers: its label from the
/// pin key (left out when the key shortened a quoted part), its icon as last seen. A pinned
/// submenu shows "Loading…" inside until it is in.
fn coming_row(key: &str, ix: usize) -> Option<MenuEntry> {
    let known = crate::menu_pin_looks::label(key);
    let label = known.as_deref().unwrap_or(key.rsplit(" › ").next()?).trim();
    if label.is_empty() || label.contains('…') {
        return None;
    }
    let icon = crate::menu_pin_looks::icon(key).map(MenuIcon::new);
    if pin_is_submenu(key) {
        return Some(MenuEntry::Submenu {
            label: label.to_string().into(),
            access: None,
            enabled: true,
            icon,
            glyph: None,
            children: vec![placeholder(t!("menu.loading"))],
            shell: true,
            lazy: None,
            key: None,
            pin: Some(key.to_string()),
        });
    }
    Some(MenuEntry::Item(MenuItem {
        label: label.to_string().into(),
        access: None,
        shortcut: None,
        command: MenuCommand::PinPending(ix),
        enabled: true,
        icon,
        glyph: None,
        checked: false,
        bold: false,
        danger: false,
        pin: Some(key.to_string()),
        verb: None,
    }))
}

/// Pin key of a Windows menu row, an item's or a whole submenu's.
pub(super) fn entry_pin(entry: &MenuEntry) -> Option<&str> {
    match entry {
        MenuEntry::Item(item) => item.pin.as_deref(),
        MenuEntry::Submenu { pin, .. } => pin.as_deref(),
        MenuEntry::Actions(_) | MenuEntry::Separator => None,
    }
}

/// Finds the row with pin key `key` in a Windows menu, an item or a whole submenu, including
/// inside submenus.
pub(super) fn find_pinned<'a>(entries: &'a [MenuEntry], key: &str) -> Option<&'a MenuEntry> {
    find_pinned_as(entries, key, None)
}

fn find_pinned_as<'a>(
    entries: &'a [MenuEntry],
    key: &str,
    verb: Option<&str>,
) -> Option<&'a MenuEntry> {
    fn search<'a>(
        entries: &'a [MenuEntry],
        key: &str,
        verb: Option<&str>,
        fallback: &mut Option<&'a MenuEntry>,
        ambiguous: &mut bool,
    ) -> Option<&'a MenuEntry> {
        for entry in entries {
            if let Some(pin)=entry_pin(entry)
          && verb.is_none_or(|expected|matches!(entry,MenuEntry::Item(item) if item.verb.as_deref().is_some_and(|v|v.eq_ignore_ascii_case(expected)))){
           if pin==key{return Some(entry);}
           if crate::menu_names::matches_pin(pin,key) && fallback.replace(entry).is_some(){*ambiguous=true;}
        }
            if let MenuEntry::Submenu { children, .. } = entry
                && let Some(found) = search(children, key, verb, fallback, ambiguous)
            {
                return Some(found);
            }
        }
        None
    }
    let mut fallback = None;
    let mut ambiguous = false;
    let exact = search(entries, key, verb, &mut fallback, &mut ambiguous);
    exact.or(if ambiguous { None } else { fallback })
}

/// What "More options" leaves out (#702, #735, #731).
#[cfg(test)]
mod duplicate_tests {
    use super::super::item;
    use super::*;

    fn shell_item(label: &str, verb: Option<&str>) -> ShellMenuEntry {
        ShellMenuEntry::Item {
            id: 1,
            verb: verb.map(Into::into),
            label: label.into(),
            access: None,
            enabled: true,
            checked: false,
            default: false,
            icon: None,
        }
    }

    fn shell_submenu(label: &str, children: Vec<ShellMenuEntry>) -> ShellMenuEntry {
        ShellMenuEntry::Submenu {
            label: label.into(),
            access: None,
            enabled: true,
            icon: None,
            children,
            lazy: None,
        }
    }

    fn iris_new() -> MenuEntry {
        MenuEntry::Submenu {
            label: "New".into(),
            access: None,
            enabled: true,
            icon: None,
            glyph: None,
            children: Vec::new(),
            shell: false,
            lazy: None,
            key: Some("new"),
            pin: None,
        }
    }

    fn labels(entries: &[ShellMenuEntry]) -> Vec<&str> {
        entries
            .iter()
            .map(|e| match e {
                ShellMenuEntry::Item { label, .. } | ShellMenuEntry::Submenu { label, .. } => {
                    label.as_str()
                }
                ShellMenuEntry::Separator => "—",
            })
            .collect()
    }

    /// Windows' menu as it comes for a file and a folder's empty space, every kind of row Iris
    /// has its own of, and some it hasn't.
    fn windows_menu() -> Vec<ShellMenuEntry> {
        vec![
            shell_item("Open in Terminal", Some(WINDOWS_TERMINAL)),
            shell_item("Open with...", Some("OpenAs")),
            shell_submenu(
                "Open with",
                vec![
                    shell_item("Photos", None),
                    ShellMenuEntry::Separator,
                    shell_item("Choose another app", Some("openas")),
                ],
            ),
            ShellMenuEntry::Separator,
            shell_submenu("Give access to", vec![shell_item("Specific people…", None)]),
            shell_submenu("Nouveau", Vec::new()),
            shell_item("Scan with Defender", None),
        ]
    }

    #[test]
    fn rows_iris_has_go() {
        use MenuCommand as C;
        let ours = vec![
            item("Open in Terminal".to_owned(), None, C::OpenTerminal),
            item("Open with…".to_owned(), None, C::ChooseApp),
            iris_new(),
        ];
        // The Windows app picker remains available; Iris already provides New and Terminal.
        let kept = without_duplicates(windows_menu(), &ours, &[]);
        assert_eq!(
            labels(&kept),
            [
                "Open with...",
                "Open with",
                "—",
                "Give access to",
                "Scan with Defender"
            ]
        );
    }

    #[test]
    fn rows_iris_hasnt_stay() {
        // A file's menu: no "New" of Iris's, so Windows' stays whatever it is called; Open in
        // Terminal and Open with hidden in Settings, so Windows' stay too.
        let kept = without_duplicates(windows_menu(), &[], &[]);
        assert_eq!(
            labels(&kept),
            [
                "Open in Terminal",
                "Open with...",
                "Open with",
                "—",
                "Give access to",
                "Nouveau",
                "Scan with Defender"
            ]
        );
    }

    #[test]
    fn blocked_commands_go_at_any_level() {
        let menu = vec![
            shell_item("Open in Terminal", Some(WINDOWS_TERMINAL)),
            ShellMenuEntry::Separator,
            shell_submenu(
                "Tools",
                vec![shell_item(
                    "Ask Copilot",
                    Some("{CB3B0003-8088-4EDE-8769-8B354AB2FF8C}"),
                )],
            ),
            shell_item("Properties", Some("properties")),
        ];
        let blocked = [
            "9f156763-7844-4dc4-b2b1-901f640f5155".to_owned(),
            "{cb3b0003-8088-4ede-8769-8b354ab2ff8c}".to_owned(),
        ];
        assert_eq!(
            labels(&without_blocked(menu.clone(), &blocked)),
            ["Properties"]
        );
        assert_eq!(labels(&without_blocked(menu, &[])).len(), 4);
        assert!(!is_blocked("properties", &blocked));
        assert!(is_blocked(WINDOWS_TERMINAL, &blocked));
    }
}

#[cfg(test)]
mod submenu_tests {
    #[test]
    fn pin_keys_ignore_quoted_file_names() {
        use super::pin_key;
        assert_eq!(
            pin_key(&["7-Zip", "Add to \"photos.zip\""]),
            "7-Zip › Add to \"….zip\""
        );
        assert_eq!(
            pin_key(&["7-Zip", "Add to \"report.zip\""]),
            pin_key(&["7-Zip", "Add to \"photos.zip\""])
        );
        // zh-TW "Open with Notepad": CJK corner brackets quote the app name.
        assert_eq!(pin_key(&["以「記事本」開啟 "]), "以「…」開啟");
        // zh-CN quotes with curly double quotes: 7-Zip's "Add to photos.zip".
        assert_eq!(
            pin_key(&["7-Zip", "添加到“photos.zip”"]),
            pin_key(&["7-Zip", "添加到“report.zip”"])
        );
        assert_eq!(pin_key(&["添加到“photos.zip”"]), "添加到“….zip”");
        assert_ne!(
            pin_key(&["添加到“photos.zip”"]),
            pin_key(&["添加到“photos.7z”"])
        );
        assert_eq!(pin_key(&["Send to", "Desktop"]), "Send to › Desktop");
    }
}
