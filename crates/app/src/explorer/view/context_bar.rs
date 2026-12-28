//! The pane row's controls: the search box the top bar places, and the context bar's folder and
//! selection actions, view switcher, Copy/Move to the other pane, what folds into "⋯", and the
//! info text about the folder or selection.

use rust_i18n::t;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::super::DropPlace;
use gpui::{AnyElement, App, ClickEvent, Context, Pixels, Window, div, prelude::*, px};
use iris_core::format::format_count;
use iris_core::search::MAX_HITS;

use super::super::fold::{self, Info, RowLayout, RowParts, SelectionParts};

use super::super::ops::DeletePermanently;
use super::super::toolbar::ToolbarStop as _;
use super::super::{
    CopyFiles, DeleteFiles, Explorer, ExplorerEvent, NewFolder, OpenSelected, PasteFiles,
    RenameFile, ViewMode,
};
use super::cells::lists_shares;
use crate::assets::Icon;
use crate::keynav::KeyStop as _;
use crate::theme;
use crate::workspace::TooltipBelowExt as _;
use crate::workspace::edit_layout::{ActionZone, ToolbarEdit, ToolbarItem};

/// Below this pane width context bar buttons show icons only
fn compact_bar() -> gpui::Pixels {
    crate::theme::scaled_px(860.)
}
/// Below this pane width "Copy to/Move to the other side" show icons only (split view)
fn peer_labels_min() -> gpui::Pixels {
    crate::theme::scaled_px(600.)
}

impl Explorer {
    // ───────────────────────── Context bar ─────────────────────────

    /// Shorter texts in the pane row (in split view or when the pane is narrow).
    pub(in crate::explorer) fn compact_bar(&self) -> bool {
        self.pane.split || self.measured.bar_width < compact_bar()
    }

    fn file_actions(
        &self,
        cx: &App,
    ) -> [(super::super::menu::MenuCommand, &'static str, Icon, bool); 7] {
        use super::super::menu::MenuCommand as C;
        let settings = self.path_bar.on_home();
        let folder = !settings
            && self.model.is_some()
            && !self.show_loading
            && !self.search.mode
            && !lists_shares(self.current_path());
        let selected = if self.search.mode {
            usize::from(self.search_pick.picked) * self.search_selected_count()
        } else if settings || self.show_loading {
            0
        } else {
            self.selection.len()
        };
        [
            (C::NewFolder, "new-folder", Icon::FolderPlus, folder),
            (C::Copy, "sel-copy", Icon::Copy, selected > 0),
            (
                C::Paste,
                "paste",
                Icon::Paste,
                folder && self.can_paste_files(cx),
            ),
            (C::Open, "sel-open", Icon::ArrowRight, selected > 0),
            (
                if selected > 1 && !self.search.mode {
                    C::BatchRename
                } else {
                    C::Rename
                },
                "sel-rename",
                Icon::Rename,
                selected > 0 && (!self.search.mode || selected == 1),
            ),
            (C::Delete, "sel-delete", Icon::Trash, selected > 0),
            (
                C::ToggleCompare,
                "toggle-compare",
                Icon::Compare,
                self.pane.pair_toggles,
            ),
        ]
    }

    fn visible_file_actions(
        &self,
        zone: ActionZone,
        cx: &mut App,
    ) -> Vec<(
        ToolbarItem,
        super::super::menu::MenuCommand,
        &'static str,
        Icon,
        bool,
    )> {
        let actions = self.file_actions(cx);
        let settings = &crate::settings::SettingsStore::global(cx).read(cx).settings;
        ToolbarItem::actions_in(settings, self.pane.layout_edit.as_ref(), zone)
            .into_iter()
            .filter(|item| {
                *item != ToolbarItem::Compare
                    || self.pane.pair_toggles
                    || self.pane.layout_edit.is_some()
            })
            .filter_map(|item| {
                let ix = ToolbarItem::ACTIONS.iter().position(|&kind| kind == item)?;
                let (command, id, icon, enabled) = actions[ix];
                Some((item, command, id, icon, enabled))
            })
            .collect()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    pub(in crate::explorer) fn render_file_actions(
        &self,
        zone: ActionZone,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::components::{IconButton, IconButtonSize};
        let slot = theme::h_ctl_sm() + theme::s_4();
        let shared = self.row_slots.shared.get();
        let top = zone == ActionZone::Address;
        let available = if !top {
            // Leave room for the fixed switcher and its spacing. The counts can truncate.
            width - theme::scaled_px(112.)
        } else if shared > px(0.) {
            // Each slot includes one gap, including the gap between the bar and the first action.
            shared
                - px(fold::path_bar_width(
                    f32::from(width),
                    f32::from(theme::scaled_px(1.)),
                ))
        } else {
            width - theme::scaled_px(280.)
        };
        let actions = self.visible_file_actions(zone, cx);
        let controls_folded = top && (self.row_fold.sort || self.row_fold.sync);
        let mut capacity = (available.max(px(0.)) / slot).floor() as usize;
        if top && self.pane.pair_toggles && actions.len() == 1 {
            // The trailing split pane keeps a lone action accessible, even when Sort or Sync
            // still needs its own overflow button. The address field can use its split minimum.
            capacity = capacity.max(1 + usize::from(controls_folded));
        }
        let has_more = controls_folded || actions.len() > capacity;
        let shown = actions
            .len()
            .min(capacity.saturating_sub(usize::from(has_more)));
        let edit = self.pane.layout_edit.as_ref();
        let count = if edit.is_some_and(|edit| edit.overflow_open(zone)) {
            actions.len()
        } else {
            shown
        };
        let mut buttons = actions
            .into_iter()
            .take(count)
            .map(|(item, command, id, icon, enabled)| {
                if item == ToolbarItem::Compare && enabled {
                    return ToolbarEdit::wrap(edit, item, self.compare_toggle(top, cx));
                }
                let label = file_action_label(command);
                let button = IconButton::new(id, icon, label.clone())
                    .size(IconButtonSize::Medium)
                    .quiet()
                    .danger(command == super::super::menu::MenuCommand::Delete)
                    .disabled(!enabled)
                    .caption_passthrough(!enabled)
                    .into_div()
                    .tooltip_below(label);
                let face = button.when(enabled, |button| {
                    let click = cx.listener(move |this, event: &ClickEvent, w, cx| {
                        this.run_toolbar_action(command, event, w, cx);
                    });
                    if top {
                        button.toolbar_button(id, click)
                    } else {
                        button.key_stop().on_click(click)
                    }
                });
                ToolbarEdit::wrap(edit, item, face)
            })
            .collect::<Vec<_>>();
        let mut overflow = buttons.split_off(shown);
        if edit.is_some_and(|edit| edit.overflow_open(zone)) {
            if top && self.row_fold.sort {
                overflow.push(ToolbarEdit::wrap(
                    edit,
                    ToolbarItem::Sort,
                    self.render_sort_options(window, cx),
                ));
            }
            if top && self.row_fold.sync {
                overflow.push(crate::motion::inert(self.sync_toggle(cx)));
            }
        }
        if has_more {
            let id = if top {
                "toolbar-more"
            } else {
                "status-actions-more"
            };
            let click = cx.listener(move |this, event: &ClickEvent, w, cx| {
                let commands = this
                    .visible_file_actions(zone, cx)
                    .into_iter()
                    .skip(shown)
                    .map(|(_, command, _, _, enabled)| (command, enabled));
                this.open_toolbar_actions(event.position(), commands.collect(), top, w, cx);
            });
            let more = IconButton::new(id, Icon::More, t!("sel.more"))
                .size(IconButtonSize::Medium)
                .quiet()
                .into_div()
                .tooltip_below(t!("sel.more"));
            let more = if top {
                more.toolbar_button(id, click)
            } else {
                more.key_stop().on_click(click)
            };
            buttons.push(if let Some(edit) = edit {
                edit.overflow(more, overflow, zone)
            } else {
                more.into_any_element()
            });
        }
        div()
            .id(if top {
                "fixed-file-actions"
            } else {
                "status-file-actions"
            })
            .debug_selector(move || {
                if top {
                    "address-actions"
                } else {
                    "selection-actions"
                }
                .to_owned()
            })
            .relative()
            .when(top, |d| d.child(self.info_probe()))
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_4())
            .children(buttons)
            .into_any_element()
    }

    fn run_toolbar_action(
        &mut self,
        command: super::super::menu::MenuCommand,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use super::super::menu::MenuCommand as C;
        match command {
            C::NewFolder => self.new_folder(&NewFolder, window, cx),
            C::Copy => self.copy_files(&CopyFiles, window, cx),
            C::Paste => self.paste_files(&PasteFiles, window, cx),
            C::Open => self.open_selected(&OpenSelected, window, cx),
            C::Rename => self.rename_file(&RenameFile, window, cx),
            C::BatchRename => self.open_batch_rename(window, cx),
            C::Delete => self.delete_clicked(event, window, cx),
            _ => {}
        }
    }
    /// Assign toolbar space using its available width. A newly opened virtual tab has no
    /// measurements yet, and the previous tab's selection and view do not affect these slots.
    pub(in crate::explorer) fn render_view_controls(
        &self,
        items: Vec<ToolbarItem>,
        sort_fits: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let edit = self.pane.layout_edit.as_ref();
        let mut row = div().flex().flex_none().items_center().gap(theme::s_4());
        let tool_group = || {
            div()
                .relative()
                .child(self.tools_probe())
                .flex()
                .flex_none()
                .items_center()
                .gap(theme::s_4())
        };
        let show_sync = self.pane.pair_toggles && !self.locked && !self.row_fold.sync;
        if !items.contains(&ToolbarItem::Sort) {
            row = row.child(tool_group().when(show_sync, |d| d.child(self.sync_toggle(cx))));
        }
        for item in items {
            match item {
                ToolbarItem::Sort => {
                    let mut tools = tool_group();
                    if sort_fits {
                        tools = if self.search.mode && !self.path_bar.on_home() {
                            tools.child(div().w(theme::s_6() * 2.
                                + theme::icon()
                                + theme::s_2()
                                + theme::icon_sm()))
                        } else {
                            tools.child(ToolbarEdit::wrap(
                                edit,
                                item,
                                self.render_sort_options(window, cx),
                            ))
                        };
                    }
                    if show_sync {
                        tools = tools.child(self.sync_toggle(cx));
                    }
                    row = row.child(tools);
                }
                ToolbarItem::Preview if !self.pane.split || self.pane.pair_toggles => {
                    row = row.child(ToolbarEdit::wrap(
                        edit,
                        item,
                        preview_button(self.display.preview_pane, cx),
                    ));
                }
                ToolbarItem::Split if !self.pane.split || self.pane.pair_toggles => {
                    row = row.child(ToolbarEdit::wrap(
                        edit,
                        item,
                        split_button(
                            self.pane.split,
                            cx.listener(|_, _: &ClickEvent, _, cx| {
                                cx.emit(ExplorerEvent::ToggleSplit);
                            }),
                        ),
                    ));
                }
                _ => {}
            }
        }
        if edit.is_none()
            && !self.path_bar.on_home()
            && (!self.pane.split || self.pane.pair_toggles)
        {
            row = row.children(self.render_op_center(window, cx));
        }
        row
    }

    /// The main button cycles through the folder's saved layouts. The arrow opens its settings.
    pub(crate) fn render_view_switcher(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        Self::layout_switcher(self.view_mode, cx, |this, mode, _, cx| match mode {
            ViewMode::Icons => this.show_icons(cx),
            mode => this.pick_view_mode(mode, cx),
        })
        .child(self.render_view_options(window, cx))
    }

    /// Shared by folder panes and the Recycle Bin, which keeps its own layout and options.
    pub(crate) fn layout_switcher<T: 'static>(
        current: ViewMode,
        cx: &Context<T>,
        pick: impl Fn(&mut T, ViewMode, &mut Window, &mut Context<T>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let next = next_layout(current);
        let name = layout_name(current);
        let hint = t!(
            "view.cycle",
            current = name.as_ref(),
            next = layout_name(next).as_ref()
        );
        crate::components::Segmented::new()
            .into_div()
            .id("view-switcher")
            .debug_selector(|| "view-switcher".to_owned())
            .child(
                crate::components::IconButton::new(
                    "view-cycle",
                    super::super::viewopts::view_icon(current),
                    hint.clone(),
                )
                .size(crate::components::IconButtonSize::Compact)
                .into_div()
                .key_stop()
                .toolbar_button(
                    "view-cycle",
                    cx.listener(move |this, _: &ClickEvent, window, cx| {
                        pick(this, next, window, cx);
                    }),
                )
                .tooltip_below(hint),
            )
    }

    /// A click on a Delete button: Shift deletes permanently after asking, as in File Explorer.
    fn delete_clicked(&mut self, e: &ClickEvent, w: &mut Window, cx: &mut Context<Self>) {
        if e.modifiers().shift {
            self.delete_permanently(&DeletePermanently, w, cx);
        } else {
            self.delete_files(&DeleteFiles, w, cx);
        }
    }

    /// The widths the selection's layouts are made of (see [`fold`]), from the tokens they are
    /// drawn with: the buttons in `order` and, in split view (`peer`), what Copy to/Move to's
    /// labels add.
    fn selection_parts(
        &self,
        order: &[Act],
        peer: Option<&Path>,
        window: &Window,
    ) -> SelectionParts {
        let divider = px(1.) + theme::s_4() * 2.;
        let icon_button = theme::s_6() * 2. + theme::icon();
        // Outlined: a 1 px border on each side.
        let outlined = theme::s_8() * 2. + theme::icon() + px(2.);
        let buttons = order
            .iter()
            .map(|act| {
                let w = match act {
                    Act::MoveToPeer => outlined,
                    // With the divider that ends Copy to/Move to, 4 px after them.
                    Act::CopyToPeer => outlined + theme::s_4() + divider,
                    _ => icon_button,
                };
                f32::from(w)
            })
            .collect();
        let labels = peer
            .filter(|_| self.measured.paper_width >= peer_labels_min())
            .map_or(px(0.), |peer| {
                let name = peer_name(peer);
                [
                    t!("sel.copy_to", name = name),
                    t!("sel.move_to", name = name),
                ]
                .iter()
                .map(|label| {
                    let text = super::super::top_bar::text_width(
                        label,
                        theme::fs_12(),
                        gpui::FontWeight::NORMAL,
                        window,
                    )
                    .ceil();
                    // The gap between the icon and the label.
                    theme::s_6() + text
                })
                .fold(px(0.), |sum, w| sum + w)
            });
        SelectionParts {
            buttons,
            labels: f32::from(labels),
            more: f32::from(theme::h_ctl_sm()),
            gap: f32::from(theme::s_4()),
        }
    }

    /// How the pane row fits next to the path bar's share of it (#388, #474, #528): the view
    /// switcher gives way to the view options button, Sort moves into "⋯", the selection's
    /// buttons move into "⋯" one at a time (see [`fold`]). The share comes from the pane's width
    /// alone ([`Self::path_bar_share`]), so the folder shown, deep or not, changes nothing here;
    /// the path bar collapses levels in whatever box it gets. The room is what the path bar, the
    /// row's info (the folder's buttons or the selection's) and the view tools that fold took on
    /// the last frame: their sum doesn't change with what they show, so the choice settles at
    /// once. With nothing selected the info stays as wide as it was drawn. Before the row was
    /// laid out, the pane's width decides between everything and everything folded.
    pub(in crate::explorer) fn row_layout(&self, selecting: bool, window: &Window) -> RowLayout {
        let info = if selecting {
            let count = self.selection.len();
            let peer = self.peer_target();
            let order = hide_order(peer.is_some(), count);
            Info::Selection(self.selection_parts(order, peer, window))
        } else {
            Info::Folder {
                rest: f32::from(self.row_slots.rest.get()),
            }
        };
        // Synchronized browsing and compare (the last pane of a split tab): 28 px each, 4 apart,
        // and the gap before them. A pinned tab has no synchronized browsing.
        let toggles = if self.pane.pair_toggles {
            let n = if self.locked { 1. } else { 2. };
            (theme::s_6() * 2. + theme::icon()) * n + theme::s_4() * n
        } else {
            px(0.)
        };
        let view = f32::from(theme::h_ctl() + theme::s_20() + theme::s_2() * 3.);
        let parts = RowParts {
            switcher: view,
            view,
            // As wide as the view options button, and a gap.
            sort: if self.search.mode {
                0.
            } else {
                f32::from(
                    theme::s_6() * 2.
                        + theme::icon()
                        + theme::s_2()
                        + theme::icon_sm()
                        + theme::s_4(),
                )
            },
            toggles: f32::from(toggles),
            more: f32::from(theme::h_ctl_sm() + theme::s_4()),
            info,
        };
        let path = self.path_bar.slot.get();
        if path <= px(0.) {
            self.path_bar.set_ahead(None);
            self.row_slots.measured_row.set(false);
            let needs = if self.pane.split { 600. } else { 720. };
            let room = if selecting && self.measured.paper_width < theme::scaled_px(needs) {
                0.
            } else {
                f32::INFINITY
            };
            return fold::row_layout(room, 0., &parts);
        }
        let (info, tools) = (self.row_slots.info.get(), self.row_slots.tools.get());
        // Added up in the screen's pixels, whole numbers: at 125 % the widths have fractions that
        // f32 doesn't hold, and the same room came to a hair more or less depending on how the
        // three shared it. Where the row fits to the pixel, that went back and forth between two
        // layouts for ever (#3042).
        let scale = window.scale_factor();
        let [path, info, tools] = [path, info, tools].map(f32::from);
        let on_screen = [path, info, tools].map(|width| (width * scale).round());
        let room = on_screen.iter().sum::<f32>() / scale;
        let share = self.path_bar_share();
        let layout = fold::row_layout(room, share, &parts);
        // What the path bar gets in this frame: the measured slot moved by what the info and the
        // tools take now against what they took when it was measured. The measured width alone
        // is a frame late whenever the info changes (going up selects the folder left), and
        // the levels of a long path folded for the old width in that frame (#2129). A squeezed
        // row isn't predicted: its slot is the pane's own minimum.
        let ahead = if layout.squeezed {
            self.row_slots.measured_row.set(false);
            None
        } else {
            let (info_w, tools_w) = parts.widths(&layout);
            let now = info_w.ceil() + tools_w.ceil();
            self.row_slots
                .measured_row
                .replace(true)
                .then(|| px((room - now).max(0.)))
        };
        self.path_bar.set_ahead(ahead);
        // Once per change: the row draws on every hover.
        let seen = (path, info, tools, share, layout);
        if log::log_enabled!(target: "iris::fold", log::Level::Debug)
            && self.row_slots.logged.replace(Some(seen)) != Some(seen)
        {
            let (info_width, tools_width) = parts.widths(&layout);
            log::debug!(
                target: "iris::fold",
                "room {room} = path slot {path} + info {info} + tools {tools}; path bar's share \
                 {share}, info {info_width} and tools {tools_width} wide: {layout:?}",
            );
        }
        layout
    }

    /// The width the path bar keeps in this pane's row, whatever folder it shows (#528): see
    /// [`fold::path_bar_width`], from the pane's width with the preview pane it spans.
    pub(super) fn path_bar_share(&self) -> f32 {
        fold::path_bar_width(
            f32::from(self.measured.bar_width),
            f32::from(theme::scaled_px(1.)),
        )
    }

    /// Tests: the width the path bar keeps in this pane's row.
    #[cfg(test)]
    pub(crate) fn path_bar_share_for_test(&self) -> Pixels {
        px(self.path_bar_share())
    }

    /// Tests: the pane row's slots and what its layout was decided from, to say why a row came
    /// out as it did.
    #[cfg(test)]
    pub(crate) fn row_debug_for_test(&self) -> String {
        format!(
            "path slot {:?}, info {:?}, tools {:?}; {:?}",
            self.path_bar.slot.get(),
            self.row_slots.info.get(),
            self.row_slots.tools.get(),
            self.row_fold,
        )
    }

    pub(in crate::explorer) fn shared_slot_probe(&self) -> impl IntoElement + use<> {
        slot_probe(&self.row_slots.shared)
    }

    /// Records the width of the pane row's info (the folder's or the selection's buttons) for
    /// [`Self::row_layout`], drawing once more when it changed, as the path bar's slot does
    /// (they change together, so this adds no frame of its own).
    fn info_probe(&self) -> impl IntoElement + use<> {
        slot_probe(&self.row_slots.info)
    }

    /// Records the width of the view tools that fold ("⋯", Sort, the view switcher or button) for
    /// [`Self::row_layout`], as [`Self::info_probe`] does.
    fn tools_probe(&self) -> impl IntoElement + use<> {
        slot_probe(&self.row_slots.tools)
    }

    /// The other pane's folder, when copying or moving there makes sense: split view with the other
    /// side somewhere else. Both sides on the same folder would copy items onto themselves.
    fn peer_target(&self) -> Option<&Path> {
        let peer = self.pane.peer.as_deref()?;
        (self.current_path() != Some(peer)).then_some(peer)
    }

    /// Where a drop on item `ix` goes, and whether the item itself is that target (drawn as
    /// one). A folder takes drops itself. A file inside a folder expanded in the list passes them
    /// to that folder, which is where it sits (#260): dropped on the folder's own file, a file
    /// stays put instead of moving up a level. Other files take none (the list's folder does).
    pub(in crate::explorer) fn drop_dir(&self, ix: usize) -> Option<(PathBuf, bool)> {
        if self.search.mode {
            return self.path_at(ix).filter(|(_, is_dir)| *is_dir);
        }
        let model = self.model.as_ref()?;
        let entry = self.view()?.get(ix)?.clone();
        if entry.is_dir_like() {
            return Some((model.path.join(&*entry.name), true));
        }
        iris_core::tree::parent(&entry.name).map(|parent| (model.path.join(parent), false))
    }

    /// Item `ix` as a place to drop on, if it is a program, a batch script or a shortcut, which
    /// opens files dropped on it (#458) unless the shortcut leads to a folder (#1786); `None` for
    /// any other item. Among search results only a shortcut to a folder takes any.
    pub(super) fn drop_program(&self, ix: usize, cx: &Context<Self>) -> Option<DropPlace> {
        if self.search.mode {
            let (path, _) = self.path_at(ix).filter(|(_, is_dir)| !is_dir)?;
            return DropPlace::shortcut(&path, None, Self::drop_tab(cx));
        }
        let model = self.model.as_ref()?;
        let view = self.view()?;
        let entry = view.get(ix)?;
        (!entry.is_dir_like() && super::super::dnd::runs_dropped_files(&entry.name))
            .then(|| DropPlace::program(model.path.join(&*entry.name), Self::drop_tab(cx)))
    }

    /// Total size of the selection: its files, and its folders whose size is known (see
    /// [`Self::selection_totals`]).
    pub(crate) fn selected_size(&self) -> Option<u64> {
        self.selection_totals()?.size
    }

    /// What the status row under the list says about the folder or the search: the item
    /// count and the like (`explorer/status_chip.rs`).
    pub(crate) fn info_parts(&self, cx: &App) -> Vec<String> {
        let mut parts: Vec<String> = Vec::new();
        if self.search.global {
            return self.computer_info(cx);
        }
        if self.search.mode {
            if let Some(r) = &self.search.results {
                let mut s = tn!("info.matched", r.matched as usize).into_owned();
                if r.matched as usize > MAX_HITS {
                    s.push_str(&t!("info.showing_first", count = format_count(MAX_HITS)));
                }
                parts.push(s);
                let scanned = if r.contents {
                    tn!("info.content_read", r.read as usize).into_owned()
                } else {
                    t!("info.scanned", count = format_count(r.scanned as usize)).into_owned()
                };
                parts.push(if r.searching {
                    t!("info.searching", scanned = scanned).into_owned()
                } else {
                    scanned
                });
                if r.truncated {
                    parts.push(t!("info.truncated").into_owned());
                }
                let unread = r.unread.saturating_add(u64::from(r.errors));
                if unread > 0 {
                    parts.push(tn!("info.unreadable", unread as usize).into_owned());
                }
            }
            return parts;
        }
        // Once the list says "Loading", the old folder's counts would read as the new one's.
        if let Some(model) = self.model.as_ref().filter(|_| !self.show_loading) {
            let total = format_count(model.entries.len());
            parts.push(if self.is_filtering() {
                let shown = self.view().map_or(0, |v| v.len());
                t!("info.filtered", shown = format_count(shown), total = total).into_owned()
            } else {
                tn!("info.items", model.entries.len()).into_owned()
            });
            if self.is_filtering() {
                parts.extend(self.content_info());
            }
            if self.hidden_count > 0 {
                let count = format_count(self.hidden_count);
                parts.push(if self.compact_bar() {
                    t!("info.hidden_short", count = count).into_owned()
                } else {
                    t!("info.hidden", count = count).into_owned()
                });
            }
            // Cached contents of a network folder: fresh data still loading or server unreachable.
            if self.showing_cached {
                parts.push(if self.error.is_some() {
                    t!("info.cached_offline").into_owned()
                } else {
                    t!("info.cached_refreshing").into_owned()
                });
            }
        }
        if self.pending.is_some() {
            parts.push(t!("info.loading").into_owned());
        }
        parts
    }
}

/// The other pane's folder as Copy to/Move to name it.
fn peer_name(peer: &Path) -> String {
    peer.file_name().map_or_else(
        || peer.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// The selection's buttons, as [`hide_order`] lists them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Act {
    Open,
    Rename,
    Cut,
    Copy,
    MoveToPeer,
    CopyToPeer,
    Delete,
}

/// The selection's buttons in the order they move into "⋯" as the pane row narrows (#528), the
/// least used first: Open (Enter and a double click do it), Rename (F2), Cut, Copy, and Delete
/// last. In split view Copy to/Move to the other side take the place of Open, Cut, Copy and
/// Rename; Move to goes before Copy to, as Cut goes before Copy.
const fn hide_order(peer: bool, count: usize) -> &'static [Act] {
    match (peer, count) {
        (true, _) => &[Act::MoveToPeer, Act::CopyToPeer, Act::Delete],
        (false, 1) => &[Act::Open, Act::Rename, Act::Cut, Act::Copy, Act::Delete],
        (false, _) => &[Act::Open, Act::Cut, Act::Copy, Act::Delete],
    }
}

/// Records the width of the element it's drawn in into `slot`, drawing once more on the next
/// frame when it changed: a refresh while drawing is dropped (#528).
fn slot_probe(slot: &super::super::path_bar::SlotWidth) -> impl IntoElement + use<> {
    let slot = Rc::clone(slot);
    gpui::canvas(
        move |b, window, _| {
            if slot.replace(b.size.width) != b.size.width {
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Toggle the side preview pane (setting shared by all tabs).
fn preview_button(on: bool, cx: &mut Context<Explorer>) -> impl IntoElement + use<> {
    use crate::settings::SettingsStore;
    crate::components::Toggle::new("toggle-preview", Icon::Preview, t!("ctx.preview"), on)
        .into_div()
        .toolbar_button(
            "toggle-preview",
            cx.listener(move |_, _: &ClickEvent, _, cx| {
                SettingsStore::global(cx)
                    .update(cx, |s, cx| s.update(|st| st.preview_pane = !on, cx));
            }),
        )
        .tooltip_below(t!("ctx.preview"))
}

/// Split / unsplit.
fn split_button(
    split: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = if split {
        t!("ctx.split_off")
    } else {
        t!("ctx.split_on")
    };
    crate::components::Toggle::new(
        // Different ids per state so the old tooltip ("Split into two panes") doesn't linger
        // after the click.
        if split { "toggle-split-off" } else { "toggle-split" },
        Icon::Split,
        label.clone(),
        split,
    )
    .into_div()
    // One id in both states, so the keyboard stays on it.
    // This shared button lives on the right. Do not activate that pane on
    // mouse-down before the click chooses which side to retain.
    .when(split, |d| d.on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()))
    .toolbar_button("toggle-split", on_click)
    .tooltip_below(label)
}

const fn next_layout(mode: ViewMode) -> ViewMode {
    match mode {
        ViewMode::Details => ViewMode::Icons,
        ViewMode::Icons => ViewMode::Columns,
        ViewMode::Columns => ViewMode::Details,
    }
}

fn layout_name(mode: ViewMode) -> std::borrow::Cow<'static, str> {
    match mode {
        ViewMode::Details => t!("ctx.view_details"),
        ViewMode::Icons => t!("view.icons"),
        ViewMode::Columns => t!("ctx.view_columns"),
    }
}

pub(in crate::explorer) fn file_action_label(
    command: super::super::menu::MenuCommand,
) -> std::borrow::Cow<'static, str> {
    use super::super::menu::MenuCommand as C;
    match command {
        C::NewFolder => t!("ctx.new_folder"),
        C::Copy => t!("sel.copy"),
        C::Paste => t!("ctx.paste"),
        C::Open => t!("sel.open"),
        C::Rename => t!("sel.rename"),
        C::BatchRename => t!("menu.batch_rename"),
        C::Delete => t!("sel.delete"),
        C::ToggleCompare => t!("compare.compare_tip"),
        _ => unreachable!("toolbar only contains file actions"),
    }
}
