//! The layout editor's draft is local to one window and saved only on Done.

use gpui::{
    AnyElement, ClickEvent, Context, FocusHandle, KeyDownEvent, Render, Window, div, prelude::*,
    svg,
};
use rust_i18n::t;
use serde::{Deserialize, Serialize};

use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::keynav::KeyStop as _;
use crate::settings::{Settings, SettingsStore, SidebarSection, TabLayout};
use crate::theme;

use super::Workspace;

mod transitions;

gpui::actions!(workspace, [EditLayout]);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ToolbarItem {
    Sort,
    Preview,
    Split,
    // Kept for reading older toolbar preferences. The operation history has a fixed slot.
    Operations,
    Back,
    Refresh,
    NewFolder,
    Copy,
    Paste,
    Open,
    Rename,
    Delete,
    Up,
    Compare,
}

/// The two places file actions can be placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActionZone {
    Address,
    Status,
}

impl ToolbarItem {
    pub(crate) const CONTROLS: [Self; 3] = [Self::Sort, Self::Preview, Self::Split];
    pub(crate) const NAVIGATION: [Self; 3] = [Self::Back, Self::Up, Self::Refresh];
    pub(crate) const ACTIONS: [Self; 7] = [
        Self::NewFolder,
        Self::Copy,
        Self::Paste,
        Self::Open,
        Self::Rename,
        Self::Delete,
        Self::Compare,
    ];

    fn all() -> Vec<Self> {
        Self::CONTROLS
            .into_iter()
            .chain(Self::NAVIGATION)
            .chain(Self::ACTIONS)
            .collect()
    }

    pub(crate) fn visible(
        settings: &Settings,
        edit: Option<&ToolbarEdit>,
        group: &[Self],
    ) -> Vec<Self> {
        let (order, hidden) = edit.map_or(
            (&settings.toolbar_order, &settings.toolbar_hidden),
            |edit| (&edit.order, &edit.hidden),
        );
        // Insert Up between Back and Refresh when loading older saved navigation orders.
        let order = normalized_order(order, group);
        order
            .into_iter()
            .filter(|item| !hidden.contains(item))
            .collect()
    }

    pub(crate) fn actions_in(
        settings: &Settings,
        edit: Option<&ToolbarEdit>,
        zone: ActionZone,
    ) -> Vec<Self> {
        let address = edit.map_or(&settings.toolbar_address_actions, |edit| &edit.address);
        Self::visible(settings, edit, &Self::ACTIONS)
            .into_iter()
            .filter(|item| zone_of(address, *item) == zone)
            .collect()
    }

    fn group(self) -> &'static [Self] {
        if Self::NAVIGATION.contains(&self) {
            &Self::NAVIGATION
        } else if Self::ACTIONS.contains(&self) {
            &Self::ACTIONS
        } else {
            &Self::CONTROLS
        }
    }
}

fn normalized_order(saved: &[ToolbarItem], group: &[ToolbarItem]) -> Vec<ToolbarItem> {
    let mut order = ordered(saved, group);
    if group.contains(&ToolbarItem::Up) && !saved.contains(&ToolbarItem::Up) {
        order.retain(|item| *item != ToolbarItem::Up);
        let after_back = order
            .iter()
            .position(|item| *item == ToolbarItem::Back)
            .map_or(0, |i| i + 1);
        order.insert(after_back, ToolbarItem::Up);
    }
    order
}

fn zone_of(address: &[ToolbarItem], item: ToolbarItem) -> ActionZone {
    if address.contains(&item) {
        ActionZone::Address
    } else {
        ActionZone::Status
    }
}

pub(super) const SIDEBAR_ORDER: [SidebarSection; 3] = [
    SidebarSection::Favorites,
    SidebarSection::ThisPc,
    SidebarSection::Network,
];

pub(super) fn ordered<T: Copy + Eq>(saved: &[T], defaults: &[T]) -> Vec<T> {
    let mut items = Vec::with_capacity(defaults.len());
    for item in saved.iter().chain(defaults).copied() {
        if defaults.contains(&item) && !items.contains(&item) {
            items.push(item);
        }
    }
    items
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Toolbar(ToolbarItem),
    Sidebar(SidebarSection),
}

impl Item {
    fn display(self) -> (Icon, std::borrow::Cow<'static, str>) {
        match self {
            Self::Toolbar(ToolbarItem::Sort) => (Icon::Sort, t!("settings.sort_by")),
            Self::Toolbar(ToolbarItem::Preview) => (Icon::Preview, t!("ctx.preview")),
            Self::Toolbar(ToolbarItem::Split) => (Icon::Split, t!("ctx.split_on")),
            Self::Toolbar(ToolbarItem::Operations) => (Icon::History, t!("ops.center_title")),
            Self::Toolbar(ToolbarItem::Back) => (Icon::ArrowLeft, t!("nav.back")),
            Self::Toolbar(ToolbarItem::Up) => (Icon::ArrowUp, t!("nav.up")),
            Self::Toolbar(ToolbarItem::Refresh) => (Icon::Refresh, t!("nav.refresh")),
            Self::Toolbar(ToolbarItem::NewFolder) => (Icon::FolderPlus, t!("ctx.new_folder")),
            Self::Toolbar(ToolbarItem::Copy) => (Icon::Copy, t!("sel.copy")),
            Self::Toolbar(ToolbarItem::Paste) => (Icon::Paste, t!("ctx.paste")),
            Self::Toolbar(ToolbarItem::Open) => (Icon::ArrowRight, t!("sel.open")),
            Self::Toolbar(ToolbarItem::Rename) => (Icon::Rename, t!("sel.rename")),
            Self::Toolbar(ToolbarItem::Delete) => (Icon::Trash, t!("sel.delete")),
            Self::Toolbar(ToolbarItem::Compare) => (Icon::Compare, t!("compare.compare_tip")),
            Self::Sidebar(section) => (
                super::sidebar::sections::section_icon(section),
                std::borrow::Cow::Owned(
                    super::sidebar::sections::section_id(section).1.to_string(),
                ),
            ),
        }
    }

    fn reorder(self, target: Self, editor: &mut Editor) {
        fn move_to<T: Copy + Eq>(order: &mut Vec<T>, from: T, target: T) {
            if let (Some(from_ix), Some(target_ix)) = (
                order.iter().position(|&item| item == from),
                order.iter().position(|&item| item == target),
            ) {
                order.remove(from_ix);
                order.insert(target_ix, from);
            }
        }
        match (self, target) {
            (Self::Toolbar(from), Self::Toolbar(to)) if from.group() == to.group() => {
                if ToolbarItem::ACTIONS.contains(&from) {
                    let zone = zone_of(&editor.address, to);
                    set_zone(&mut editor.address, from, zone);
                }
                move_to(&mut editor.toolbar, from, to);
            }
            (Self::Sidebar(from), Self::Sidebar(to)) => move_to(&mut editor.sidebar, from, to),
            _ => {}
        }
    }

    fn movable_action(self) -> Option<ToolbarItem> {
        match self {
            Self::Toolbar(item) if ToolbarItem::ACTIONS.contains(&item) => Some(item),
            _ => None,
        }
    }
}

fn set_zone(address: &mut Vec<ToolbarItem>, item: ToolbarItem, zone: ActionZone) {
    if zone_of(address, item) != zone {
        toggle(address, item);
    }
}

impl Item {
    fn group_id(self) -> &'static str {
        match self {
            Self::Toolbar(item) if ToolbarItem::NAVIGATION.contains(&item) => {
                "layout-navigation-item"
            }
            Self::Toolbar(item) if ToolbarItem::ACTIONS.contains(&item) => "layout-action-item",
            Self::Toolbar(_) => "layout-toolbar-item",
            Self::Sidebar(_) => "layout-sidebar-item",
        }
    }

    fn slot(self) -> usize {
        match self {
            Self::Toolbar(item) => item as usize,
            Self::Sidebar(section) => section as usize,
        }
    }

    fn index(self, editor: &Editor) -> usize {
        match self {
            Self::Toolbar(item) => ordered(&editor.toolbar, item.group())
                .iter()
                .position(|&entry| entry == item)
                .unwrap_or(0),
            Self::Sidebar(section) => editor
                .sidebar
                .iter()
                .position(|&entry| entry == section)
                .unwrap_or_else(|| 3 + usize::from(section == SidebarSection::Shelf)),
        }
    }

    fn draggable(self) -> bool {
        !matches!(
            self,
            Self::Sidebar(SidebarSection::Home | SidebarSection::Shelf)
        )
    }

    fn step(self, editor: &mut Editor, backwards: bool) {
        let items: Vec<_> = match self {
            Self::Toolbar(item) => ordered(&editor.toolbar, item.group())
                .into_iter()
                .filter(|entry| {
                    !ToolbarItem::ACTIONS.contains(&item)
                        || zone_of(&editor.address, *entry) == zone_of(&editor.address, item)
                })
                .map(Self::Toolbar)
                .collect(),
            Self::Sidebar(_) => editor.sidebar.iter().copied().map(Self::Sidebar).collect(),
        };
        if let Some(index) = items.iter().position(|&item| item == self) {
            let target = if backwards {
                index.checked_sub(1)
            } else {
                Some(index + 1)
            };
            if let Some(target) = target.and_then(|index| items.get(index)) {
                self.reorder(*target, editor);
            }
        }
    }
}

struct DragIcon {
    icon: Icon,
    grab: gpui::Point<gpui::Pixels>,
}

impl Render for DragIcon {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // GPUI anchors the preview at the original grab point, even on a wide sidebar row.
        // Center the glyph there so it follows the pointer wherever the drag started.
        let size = theme::icon();
        div()
            .size(size)
            .relative()
            .left(self.grab.x - size / 2.)
            .top(self.grab.y - size / 2.)
            .debug_selector(|| "layout-drag-icon".to_owned())
            .child(
                svg()
                    .path(self.icon.path())
                    .size_full()
                    .text_color(theme::text()),
            )
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(super) struct LayoutFeedback {
    revision: u64,
    lifted: Option<Item>,
}

struct OriginalOrder {
    toolbar: Vec<ToolbarItem>,
    address: Vec<ToolbarItem>,
    sidebar: Vec<SidebarSection>,
}

pub(super) struct Editor {
    pub(super) feedback: LayoutFeedback,
    original: Option<OriginalOrder>,
    toolbar: Vec<ToolbarItem>,
    address: Vec<ToolbarItem>,
    hidden: Vec<ToolbarItem>,
    pub(super) sidebar: Vec<SidebarSection>,
    pub(super) hidden_sections: Vec<SidebarSection>,
    tabs: TabLayout,
    return_tab: Option<u64>,
    drawer_was_open: bool,
    actions_open: Option<(usize, ActionZone)>,
    focus: FocusHandle,
}

fn toggle<T: Copy + Eq>(list: &mut Vec<T>, item: T) {
    if let Some(ix) = list.iter().position(|&current| current == item) {
        list.remove(ix);
    } else {
        list.push(item);
    }
}

impl Workspace {
    pub(super) fn open_layout_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.layout_editor.is_some() {
            return;
        }
        let return_tab = self.page_shown().then(|| self.tabs[self.active].id);
        if return_tab.is_some()
            && let Some(ix) = self
                .tabs
                .iter()
                .position(|tab| self.page_title(tab.view().entity_id()).is_none())
        {
            self.activate(ix, window, cx);
        }
        let settings = &SettingsStore::global(cx).read(cx).settings;
        let focus = cx.focus_handle();
        self.layout_editor = Some(Editor {
            toolbar: normalized_order(&settings.toolbar_order, &ToolbarItem::all()),
            address: settings.toolbar_address_actions.clone(),
            hidden: settings
                .toolbar_hidden
                .iter()
                .copied()
                .filter(|item| *item != ToolbarItem::Operations)
                .collect(),
            feedback: LayoutFeedback::default(),
            original: None,
            sidebar: ordered(&settings.sidebar_section_order, &SIDEBAR_ORDER),
            hidden_sections: settings.hidden_sections.clone(),
            tabs: settings.tab_layout,
            return_tab,
            drawer_was_open: self.narrow_sidebar_open,
            actions_open: None,
            focus: focus.clone(),
        });
        if self.narrow_fused_sidebar() && !self.tabs_horizontal(cx) {
            self.narrow_sidebar_open = true;
        }
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn preview_tab_layout(&mut self, mode: TabLayout, cx: &mut Context<Self>) {
        let narrow = self.narrow_fused_sidebar();
        if let Some(editor) = &mut self.layout_editor {
            editor.tabs = mode;
            editor.actions_open = None;
            self.narrow_sidebar_open = mode == TabLayout::Vertical && narrow;
            cx.notify();
        }
    }
    pub(super) fn finish_layout(
        &mut self,
        save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.layout_editor.take() else {
            return;
        };
        let return_tab = editor.return_tab;
        self.narrow_sidebar_open = editor.drawer_was_open;
        if save {
            SettingsStore::global(cx).update(cx, |store, cx| {
                store.update(
                    |settings| {
                        settings.toolbar_order = editor.toolbar;
                        settings.toolbar_hidden = editor.hidden;
                        settings.toolbar_address_actions = editor.address;
                        settings.sidebar_section_order = editor.sidebar;
                        settings.hidden_sections = editor.hidden_sections;
                        settings.tab_layout = editor.tabs;
                    },
                    cx,
                );
            });
        }
        if let Some(ix) = self.tabs.iter().position(|t| Some(t.id) == return_tab) {
            self.activate(ix, window, cx);
        }
        if super::welcome::resume_after_layout_editor(cx) {
            self.welcome_closing = None;
        } else {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    pub(super) fn render_layout_editor(
        &self,
        _window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let editor = self.layout_editor.as_ref()?;
        let tab_choices = [TabLayout::Horizontal, TabLayout::Vertical].map(|mode| {
            let (id, label) = if mode == TabLayout::Horizontal {
                ("layout-tabs-top", t!("settings.tabs_top"))
            } else {
                ("layout-tabs-side", t!("settings.tabs_side"))
            };
            layout_choice(id, mode, label, editor.tabs == mode).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.preview_tab_layout(mode, cx);
                },
            ))
        });
        let owner = cx.entity().downgrade();
        let hidden = editor
            .hidden
            .iter()
            .copied()
            .map(Item::Toolbar)
            .chain(editor.hidden_sections.iter().copied().map(Item::Sidebar));
        let dock =
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(theme::s_8())
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(theme::s_8())
                        .children(tab_choices),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(theme::s_4())
                        .child(
                            layout_button("layout-reset", t!("settings.layout_reset"), false)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    if let Some(editor) = this.layout_editor.as_mut() {
                                        let defaults = Settings::default();
                                        editor.feedback.revision += 1;
                                        editor.toolbar = ToolbarItem::all();
                                        editor.address.clear();
                                        editor.hidden.clear();
                                        editor.sidebar = SIDEBAR_ORDER.to_vec();
                                        editor.hidden_sections = defaults.hidden_sections;
                                        editor.tabs = defaults.tab_layout;
                                        editor.actions_open = None;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            layout_button("layout-close", t!("confirm.cancel"), false).on_click(
                                cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.finish_layout(false, window, cx);
                                }),
                            ),
                        )
                        .child(
                            layout_button("layout-apply", t!("settings.layout_done"), true)
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.finish_layout(true, window, cx);
                                })),
                        ),
                );
        Some(
            div()
                .id("iris-layout-editor")
                .a11y(gpui::Role::Dialog, t!("settings.edit_layout"))
                .window_control_area(gpui::WindowControlArea::Client)
                .track_focus(&editor.focus)
                .flex_none()
                .border_t_1()
                .border_color(theme::line())
                .bg(theme::overlay())
                .px(theme::s_12())
                .py(theme::s_8())
                .flex()
                .flex_col()
                .gap(theme::s_4())
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(theme::s_8())
                        .child(
                            div()
                                .font_weight(theme::FW_STRONG)
                                .child(t!("settings.edit_layout").into_owned()),
                        )
                        .child(
                            div()
                                .text_size(theme::fs_12())
                                .text_color(theme::text_muted())
                                .child(t!("settings.edit_layout_desc").into_owned()),
                        ),
                )
                .child(
                    div()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        .child(t!("settings.layout_move_file_actions").into_owned()),
                )
                .when(
                    !editor.hidden.is_empty() || !editor.hidden_sections.is_empty(),
                    |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(theme::s_4())
                                .child(
                                    div()
                                        .text_size(theme::fs_12())
                                        .text_color(theme::text_muted())
                                        .child(t!("settings.layout_restore_hidden").into_owned()),
                                )
                                .children(
                                    hidden
                                        .map(|item| restore_item(item.index(editor), item, &owner)),
                                ),
                        )
                    },
                )
                .child(dock)
                .map(|d| crate::motion::appear_in_place(d, "layout-editor-enter")),
        )
    }
}

fn layout_button(
    id: &'static str,
    label: std::borrow::Cow<'static, str>,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .key_stop()
        .a11y_button(label.clone())
        .cursor_pointer()
        .px(theme::s_12())
        .py(theme::s_6())
        .rounded(theme::r_8())
        .bg(if primary {
            theme::wash_strong()
        } else {
            theme::wash()
        })
        .hover(|d| d.bg(theme::wash_strong()))
        .child(label.into_owned())
}

fn tab_diagram(mode: TabLayout) -> gpui::Div {
    let horizontal = mode == TabLayout::Horizontal;
    let mut strip = div()
        .flex()
        .gap(theme::s_2())
        .p(theme::s_2())
        .bg(theme::wash());
    strip = if horizontal {
        strip.h(theme::s_8())
    } else {
        strip.flex_col().w(theme::s_12())
    };
    for index in 0..3 {
        strip = strip.child(
            div()
                .rounded(theme::s_2())
                .bg(if index == 0 {
                    theme::signal()
                } else {
                    theme::text_disabled()
                })
                .when(horizontal, |d| d.w(theme::s_8()).h_full())
                .when(!horizontal, |d| d.h(theme::s_4()).w_full()),
        );
    }
    let page = div()
        .flex_1()
        .p(theme::s_4())
        .flex()
        .flex_col()
        .gap(theme::s_2())
        .children([18., 12.].map(|w| {
            div()
                .h(theme::s_2())
                .w(theme::scaled_px(w))
                .bg(theme::line_strong())
        }));
    div()
        .w(theme::scaled_px(48.))
        .h(theme::scaled_px(32.))
        .flex_none()
        .rounded(theme::r_4())
        .border_1()
        .border_color(theme::line_strong())
        .overflow_hidden()
        .bg(theme::surface())
        .flex()
        .when(horizontal, gpui::Styled::flex_col)
        .child(strip)
        .child(page)
}

fn layout_choice(
    id: &'static str,
    mode: TabLayout,
    label: std::borrow::Cow<'static, str>,
    selected: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .key_stop()
        .a11y_button(label.clone())
        .aria_toggled(crate::a11y::toggled(selected))
        .cursor_pointer()
        .px(theme::s_8())
        .py(theme::s_6())
        .rounded(theme::r_8())
        .border_1()
        .relative()
        .border_color(theme::line())
        .interaction_ink(crate::components::button_ink(
            theme::wash(),
            theme::wash_strong(),
            None,
        ))
        .child(crate::motion::selection_mark(
            selected,
            div()
                .rounded(theme::r_8())
                .border_1()
                .border_color(theme::signal())
                .bg(theme::wash_strong()),
        ))
        .flex()
        .items_center()
        .gap(theme::s_6())
        .child(tab_diagram(mode))
        .child(label.into_owned())
}

fn restore_item(
    ix: usize,
    item: Item,
    owner: &gpui::WeakEntity<Workspace>,
) -> gpui::Stateful<gpui::Div> {
    let (icon, name) = item.display();
    let face = div()
        .flex()
        .items_center()
        .gap(theme::s_6())
        .px(theme::s_8())
        .py(theme::s_4())
        .rounded(theme::r_4())
        .bg(theme::wash())
        .child(
            svg()
                .path(icon.path())
                .size(theme::icon())
                .text_color(theme::text_muted()),
        )
        .child(name.into_owned())
        .child(
            svg()
                .path(Icon::Plus.path())
                .size(theme::icon_sm())
                .text_color(theme::signal()),
        );
    editable_face(ix, 0, item, true, LayoutFeedback::default(), owner, face)
}

// Draw the editing outline on the hit area so the original control keeps its size.
#[expect(
    clippy::too_many_lines,
    reason = "describes the operation and its completion in one place"
)]
fn editable_face(
    ix: usize,
    pane: usize,
    item: Item,
    hidden: bool,
    feedback: LayoutFeedback,
    owner: &gpui::WeakEntity<Workspace>,
    face: impl IntoElement,
) -> gpui::Stateful<gpui::Div> {
    let (_, name) = item.display();
    let group = item.group_id();
    let sidebar = matches!(item, Item::Sidebar(_));
    let draggable = !hidden && item.draggable();
    let action = if hidden {
        t!("settings.layout_restore_hidden")
    } else if draggable {
        t!("settings.layout_hide_reorder")
    } else {
        t!("settings.layout_hide")
    };
    let tip = format!("{name}\n{action}");
    let hit = div()
        .id("edit-hit")
        .absolute()
        .inset_0()
        .size_full()
        .occlude()
        .key_stop()
        .a11y_button(name.clone())
        .aria_description(action.into_owned())
        .aria_toggled(crate::a11y::toggled(!hidden))
        .window_control_area(gpui::WindowControlArea::Client)
        .rounded(theme::r_4())
        .border_1()
        .border_color(theme::line())
        .when(!hidden, |d| {
            d.border_dashed().border_color(theme::signal_line())
        })
        .hover(|d| d.border_color(theme::signal()).bg(theme::signal_wash()))
        .tooltip(super::tooltip(tip))
        .cursor_pointer()
        .on_click(bind(owner, move |this, _: &ClickEvent, _, cx| {
            if let Some(editor) = this.layout_editor.as_mut() {
                editor.feedback.revision += 1;
                match item {
                    Item::Toolbar(item) => toggle(&mut editor.hidden, item),
                    Item::Sidebar(item) => toggle(&mut editor.hidden_sections, item),
                }
                cx.notify();
            }
        }))
        .when(draggable, |d| {
            let source = owner.clone();
            d.on_drag(item, move |item, grab, _, cx| {
                let _ = source.update(cx, |ws, cx| {
                    if let Some(editor) = &mut ws.layout_editor {
                        editor.original = Some(OriginalOrder {
                            toolbar: editor.toolbar.clone(),
                            address: editor.address.clone(),
                            sidebar: editor.sidebar.clone(),
                        });
                        editor.feedback.lifted = Some(*item);
                        cx.notify();
                    }
                });
                cx.new(|_| DragIcon {
                    icon: item.display().0,
                    grab,
                })
            })
            .on_key_down(bind(owner, move |this, event: &KeyDownEvent, _, cx| {
                let key = &event.keystroke;
                if key.modifiers.alt && key.modifiers.shift {
                    let backwards = match (sidebar, key.key.as_str()) {
                        (true, "up") | (false, "left") => true,
                        (true, "down") | (false, "right") => false,
                        _ => return,
                    };
                    if let Some(editor) = this.layout_editor.as_mut() {
                        item.step(editor, backwards);
                        editor.feedback.revision += 1;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }))
        });
    let content = div().relative().child(face).child(hit);
    let content = if feedback.lifted == Some(item) && !hidden {
        content.opacity(0.18).into_any_element()
    } else {
        content.into_any_element()
    };
    div()
        .id((group, pane * 32 + item.slot()))
        .relative()
        .flex_none()
        .debug_selector(move || {
            if pane == 0 {
                format!("{group}-{ix}")
            } else {
                format!("{group}-{pane}-{ix}")
            }
        })
        .when(draggable, |slot| {
            // Use the final slot for hit testing even while its face is sliding into place.
            slot.on_drag_move(bind(
                owner,
                move |ws, e: &gpui::DragMoveEvent<Item>, _, cx| {
                    let from = *e.drag(cx);
                    let Some(editor) = &mut ws.layout_editor else {
                        return;
                    };
                    if editor.feedback.lifted != Some(from)
                        || from == item
                        || from.group_id() != group
                        || !e.bounds.contains(&e.event.position)
                    {
                        return;
                    }
                    let (pos, mid) = if sidebar {
                        (e.event.position.y, e.bounds.center().y)
                    } else {
                        (e.event.position.x, e.bounds.center().x)
                    };
                    let forward = from.index(editor) < item.index(editor);
                    let crosses_zones = from
                        .movable_action()
                        .zip(item.movable_action())
                        .is_some_and(|(a, b)| {
                            zone_of(&editor.address, a) != zone_of(&editor.address, b)
                        });
                    if crosses_zones || (forward && pos >= mid) || (!forward && pos <= mid) {
                        from.reorder(item, editor);
                        editor.feedback.revision += 1;
                        cx.notify();
                    }
                },
            ))
        })
        .child(if hidden {
            content
        } else {
            transitions::sliding_face(content, feedback.revision)
        })
        .when(
            draggable && feedback.lifted.is_some_and(|from| from.group_id() == group),
            |slot| {
                // This surface stays above the moving controls. In particular the control under
                // the pointer cannot occlude the receiver when its new slot becomes the drop target.
                slot.child(
                    div()
                        .id("layout-drop-slot")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_drop(bind(owner, move |ws, from: &Item, _, cx| {
                            if let Some(editor) = &mut ws.layout_editor
                                && editor.feedback.lifted == Some(*from)
                                && from.group_id() == group
                            {
                                editor.original = None;
                                editor.feedback.lifted = None;
                                cx.notify();
                            }
                        })),
                )
            },
        )
}

fn bind<E: 'static>(
    owner: &gpui::WeakEntity<Workspace>,
    f: impl Fn(&mut Workspace, &E, &mut Window, &mut Context<Workspace>) + 'static,
) -> impl Fn(&E, &mut Window, &mut gpui::App) + 'static {
    let owner = owner.clone();
    move |event, window, cx| {
        let _ = owner.update(cx, |ws, cx| f(ws, event, window, cx));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToolbarEdit {
    feedback: LayoutFeedback,
    owner: gpui::WeakEntity<Workspace>,
    open_zone: Option<ActionZone>,
    order: Vec<ToolbarItem>,
    hidden: Vec<ToolbarItem>,
    address: Vec<ToolbarItem>,
    pane: usize,
}
impl ToolbarEdit {
    pub(crate) fn overflow_open(&self, zone: ActionZone) -> bool {
        self.open_zone == Some(zone)
    }

    /// The empty part of either bar is a drop target, including when every button has left it.
    pub(crate) fn action_target(&self, zone: ActionZone) -> Option<impl IntoElement> {
        let item = self.feedback.lifted?.movable_action()?;
        let other_zone = zone_of(&self.address, item) != zone;
        Some({
            div()
                .id("layout-action-drop-zone")
                .absolute()
                .inset_0()
                .occlude()
                .when(other_zone, |d| {
                    let radius = match zone {
                        ActionZone::Address => theme::R_FULL,
                        ActionZone::Status => theme::r_4(),
                    };
                    d.rounded(radius)
                        .border_1()
                        .border_dashed()
                        .border_color(theme::signal())
                        .bg(theme::signal_wash())
                })
                .on_drag_move(bind(
                    &self.owner,
                    move |ws, event: &gpui::DragMoveEvent<Item>, _, cx| {
                        if event.bounds.contains(&event.event.position)
                            && let Some(editor) = &mut ws.layout_editor
                            && editor.feedback.lifted == Some(*event.drag(cx))
                            && zone_of(&editor.address, item) != zone
                        {
                            move_action_to_end(editor, item, zone);
                            cx.notify();
                        }
                    },
                ))
                .on_drop(bind(&self.owner, move |ws, from: &Item, _, cx| {
                    if let Some(editor) = &mut ws.layout_editor
                        && editor.feedback.lifted == Some(*from)
                    {
                        if zone_of(&editor.address, item) != zone {
                            move_action_to_end(editor, item, zone);
                        }
                        editor.original = None;
                        editor.feedback.lifted = None;
                        cx.notify();
                    }
                }))
        })
    }

    pub(crate) fn path_slot(&self, path: AnyElement) -> AnyElement {
        transitions::path_slot(path, self.feedback.revision)
    }

    pub(crate) fn wrap(
        edit: Option<&Self>,
        item: ToolbarItem,
        face: impl IntoElement,
    ) -> AnyElement {
        let Some(edit) = edit else {
            return face.into_any_element();
        };
        let index = ordered(&edit.order, item.group())
            .iter()
            .position(|&i| i == item)
            .unwrap_or(0);
        editable_face(
            index,
            edit.pane,
            Item::Toolbar(item),
            false,
            edit.feedback,
            &edit.owner,
            face,
        )
        .into_any_element()
    }

    pub(crate) fn overflow(
        &self,
        button: impl IntoElement,
        entries: Vec<AnyElement>,
        zone: ActionZone,
    ) -> AnyElement {
        let pane = self.pane;
        let anchor =
            std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::<gpui::Pixels>::default()));
        let measured = std::rc::Rc::clone(&anchor);
        let hint = t!("settings.layout_more_actions");
        let trigger = div()
            .id("edit-more-hit")
            .absolute()
            .inset_0()
            .size_full()
            .occlude()
            .key_stop()
            .window_control_area(gpui::WindowControlArea::Client)
            .a11y_button(t!("sel.more"))
            .aria_description(hint.clone().into_owned())
            .tooltip(super::tooltip(hint))
            .cursor_pointer()
            .on_click(bind(&self.owner, move |this, _: &ClickEvent, _, cx| {
                if let Some(editor) = &mut this.layout_editor {
                    editor.actions_open = if editor.actions_open == Some((pane, zone)) {
                        None
                    } else {
                        Some((pane, zone))
                    };
                    cx.notify();
                }
            }));
        div()
            .id("edit-more")
            .relative()
            .flex_none()
            .child(button)
            .child(trigger)
            .child(
                gpui::canvas(move |bounds, _, _| measured.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .inset_0()
                    .size_full(),
            )
            .when(self.overflow_open(zone), |d| {
                d.child(
                    gpui::deferred(
                        div()
                            .id("edit-overflow-menu")
                            .absolute()
                            .map(|d| match zone {
                                ActionZone::Address => d.top_full(),
                                ActionZone::Status => d.bottom_full(),
                            })
                            .right_0()
                            .occlude()
                            .bg(theme::overlay())
                            .rounded(theme::r_8())
                            .shadow(theme::elev_float())
                            .p(theme::s_4())
                            .flex()
                            .children(entries)
                            .on_mouse_down_out(bind(
                                &self.owner,
                                move |this, event: &gpui::MouseDownEvent, _, cx| {
                                    if anchor.get().contains(&event.position) {
                                        return;
                                    }
                                    if let Some(editor) = &mut this.layout_editor
                                        && editor.actions_open == Some((pane, zone))
                                    {
                                        editor.actions_open = None;
                                        cx.notify();
                                    }
                                },
                            ))
                            .map(|d| crate::motion::appear_in_place(d, "edit-overflow-enter")),
                    )
                    .with_priority(2),
                )
            })
            .into_any_element()
    }
}

fn move_action_to_end(editor: &mut Editor, item: ToolbarItem, zone: ActionZone) {
    set_zone(&mut editor.address, item, zone);
    editor.toolbar.retain(|entry| *entry != item);
    editor.toolbar.push(item);
    editor.feedback.revision += 1;
}
impl Editor {
    pub(super) fn cancel_drag(&mut self) {
        if let Some(original) = self.original.take() {
            self.toolbar = original.toolbar;
            self.address = original.address;
            self.sidebar = original.sidebar;
            self.feedback.lifted = None;
            self.feedback.revision += 1;
        }
    }

    pub(super) fn toolbar(&self, owner: gpui::WeakEntity<Workspace>, pane: usize) -> ToolbarEdit {
        ToolbarEdit {
            feedback: self.feedback,
            owner,
            open_zone: self
                .actions_open
                .filter(|(owner, _)| *owner == pane)
                .map(|(_, zone)| zone),
            pane,
            order: self.toolbar.clone(),
            hidden: self.hidden.clone(),
            address: self.address.clone(),
        }
    }
}

impl Workspace {
    pub(super) fn tabs_horizontal(&self, cx: &gpui::App) -> bool {
        self.layout_editor.as_ref().map_or_else(
            || Self::horizontal_tabs(cx),
            |edit| edit.tabs == TabLayout::Horizontal,
        )
    }
}

impl super::sidebar::Sidebar {
    pub(super) fn editable_section(
        &self,
        section: SidebarSection,
        face: gpui::Stateful<gpui::Div>,
    ) -> gpui::Stateful<gpui::Div> {
        let Some((order, _, feedback)) = &self.props.edit_sections else {
            return face;
        };
        let ix = order
            .iter()
            .position(|s| *s == section)
            .unwrap_or_else(|| 3 + usize::from(section == SidebarSection::Shelf));
        editable_face(
            ix,
            0,
            Item::Sidebar(section),
            false,
            *feedback,
            &self.workspace,
            face,
        )
    }
    pub(super) fn section_hidden_live(&self, section: SidebarSection, cx: &gpui::App) -> bool {
        self.props.edit_sections.as_ref().map_or_else(
            || super::sidebar::section_hidden(section, cx),
            |(_, hidden, _)| hidden.contains(&section),
        )
    }
}
