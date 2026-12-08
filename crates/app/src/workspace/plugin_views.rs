//! Workspace ownership and placement of declarative plugin views.

use std::rc::Rc;

use gpui::{AnyElement, App, Context, FocusHandle, Window, div, prelude::*};
use rust_i18n::t;

use super::{Workspace, pages::Owner, settings_panel::text_button};
use crate::plugins::views::{self, Panel, Placement};
use crate::theme;

const MAX_VIEWS_PER_PLACEMENT: usize = 4;

pub(super) struct PluginTab {
    pub(super) owner: Owner,
    pub(super) panel: Rc<Panel>,
    pub(super) focus: FocusHandle,
}

impl Workspace {
    pub(crate) fn open_plugin_view(
        &mut self,
        panel: Panel,
        placement: Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        if crate::plugins::ui::is_open(window.window_handle().window_id(), cx) {
            return Err("dialog_busy");
        }
        match placement {
            Placement::Sidebar => {
                if self.pages.plugin_sidebar.len() >= MAX_VIEWS_PER_PLACEMENT {
                    return Err("view_limit");
                }
                self.pages.plugin_sidebar.push(Rc::new(panel));
            }
            Placement::Tab => {
                if self.pages.plugin_tabs.len() >= MAX_VIEWS_PER_PLACEMENT {
                    return Err("view_limit");
                }
                self.open_page_tab(window, cx);
                let focus = cx.focus_handle();
                let owner = self.owner_here(true, cx);
                window.focus(&focus, cx);
                self.pages.plugin_tabs.push(PluginTab {
                    owner,
                    panel: Rc::new(panel),
                    focus,
                });
            }
        }
        cx.notify();
        Ok(())
    }

    pub(crate) fn update_plugin_view(&mut self, panel: Panel, cx: &mut Context<Self>) -> bool {
        let Some(existing) = self
            .pages
            .plugin_sidebar
            .iter_mut()
            .chain(self.pages.plugin_tabs.iter_mut().map(|tab| &mut tab.panel))
            .find(|existing| existing.id == panel.id && existing.plugin == panel.plugin)
        else {
            return false;
        };
        *existing = Rc::new(panel);
        cx.notify();
        true
    }

    pub(crate) fn close_plugin_view(
        &mut self,
        plugin: &str,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let owns = |panel: &Panel| panel.id == id && panel.plugin == plugin;
        if let Some(index) = self
            .pages
            .plugin_sidebar
            .iter()
            .position(|panel| owns(panel))
        {
            self.pages.plugin_sidebar.remove(index);
            cx.notify();
            return true;
        }
        if let Some(index) = self
            .pages
            .plugin_tabs
            .iter()
            .position(|tab| owns(&tab.panel))
        {
            let owner = self.pages.plugin_tabs[index].owner.clone();
            if let Some(ix) = self.tab_of(&owner) {
                if ix == self.active {
                    self.dismiss_page(&owner, window, cx);
                } else if self.tabs.len() > 1 {
                    self.close_tab(ix, window, cx);
                }
            }
            self.pages.plugin_tabs.retain(|tab| !owns(&tab.panel));
            cx.notify();
            return true;
        }
        false
    }

    pub(crate) fn revoke_plugin_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let revoked: Vec<_> = self
            .pages
            .plugin_sidebar
            .iter()
            .chain(self.pages.plugin_tabs.iter().map(|tab| &tab.panel))
            .filter(|panel| !views::allowed(&panel.plugin, cx))
            .map(|panel| (panel.plugin.clone(), panel.id))
            .collect();
        for (plugin, id) in revoked {
            self.close_plugin_view(&plugin, id, window, cx);
        }
    }

    pub(super) fn sync_plugin_views(&mut self, cx: &App) {
        if self.pages.plugin_tabs.is_empty() {
            return;
        }
        let mut tabs = std::mem::take(&mut self.pages.plugin_tabs);
        tabs.retain(|tab| self.owner_alive(&tab.owner, cx));
        self.pages.plugin_tabs = tabs;
    }

    pub(super) fn plugin_tab(&self, id: gpui::EntityId) -> Option<&PluginTab> {
        self.pages
            .plugin_tabs
            .iter()
            .find(|tab| tab.owner.view == id)
    }

    pub(super) fn render_plugin_tab(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, AnyElement)> {
        let tab = self.plugin_tab(self.active_view().entity_id())?;
        let path = self.active_view().clone().update(cx, |view, cx| {
            view.render_virtual_path_row(tab.focus.clone(), "plugins.title", None, None, window, cx)
        });
        let toolbar = self.virtual_toolbar(path, None, window, cx);
        Some((
            toolbar,
            div()
                .id("plugin-tab")
                .debug_selector(|| "plugin-tab".to_owned())
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("plugin-tab-body")
                        .track_focus(&tab.focus)
                        .on_key_down(panel_keys)
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(theme::s_12())
                        .mr(theme::paper_gap())
                        .mb(theme::paper_gap())
                        .p(theme::s_16())
                        .rounded(theme::r_paper())
                        .bg(theme::paper())
                        .shadow(theme::elev_2())
                        .child(
                            div()
                                .text_size(theme::fs_15())
                                .font_weight(theme::FW_STRONG)
                                .child(tab.panel.title.clone()),
                        )
                        .child(source(&tab.panel))
                        .children(tab.panel.rows()),
                )
                .into_any_element(),
        ))
    }

    pub(super) fn render_plugin_sidebar(panels: &[Rc<Panel>]) -> Option<AnyElement> {
        if panels.is_empty() {
            return None;
        }
        let rows = panels.iter().map(|panel| {
            let plugin = panel.plugin.clone();
            let id = panel.id;
            div()
                .id(("plugin-sidebar-panel", id))
                .flex()
                .flex_col()
                .gap(theme::s_4())
                .p(theme::s_8())
                .rounded(theme::r_8())
                .bg(theme::wash())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(theme::s_4())
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(theme::FW_STRONG)
                                .child(panel.title.clone()),
                        )
                        .child(text_button(
                            "plugin-sidebar-close",
                            t!("toast.close"),
                            move |_, window, cx| {
                                let Some(owner) = window.window_handle().downcast::<Self>() else {
                                    return;
                                };
                                let plugin = plugin.clone();
                                cx.defer(move |cx| {
                                    let _ = owner.update(cx, |workspace, window, cx| {
                                        workspace.close_plugin_view(&plugin, id, window, cx);
                                    });
                                });
                            },
                        )),
                )
                .child(source(panel))
                .children(panel.rows())
        });
        Some(
            div()
                .id("plugin-sidebar-panels")
                .debug_selector(|| "plugin-sidebar-panels".to_owned())
                .on_key_down(panel_keys)
                .max_h(theme::scaled_px(180.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(theme::s_4())
                .children(rows)
                .into_any_element(),
        )
    }
}

fn panel_keys(event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut App) {
    if event.keystroke.key == "tab" {
        if event.keystroke.modifiers.shift {
            crate::keynav::prev(window, cx);
        } else {
            crate::keynav::next(window, cx);
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

fn source(panel: &Panel) -> gpui::Div {
    div()
        .text_size(theme::fs_12())
        .text_color(theme::text_muted())
        .child(t!("plugins.panel_from", id = panel.plugin.as_str()).into_owned())
}
