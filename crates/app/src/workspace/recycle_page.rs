//! Recycle Bin page. Opened from its row in the sidebar's pinned list; replaces the panes, like Settings.
//! The page itself is in `recycle_bin.rs`; this handles open/close, the top bar, and yielding on navigation.

use gpui::{AnyElement, App, ClickEvent, Context, Entity, Subscription, Window, div, prelude::*};
use rust_i18n::t;
use std::sync::Arc;

use super::Workspace;
use crate::assets::Icon;
use crate::explorer::drop_policy::Target as DropTarget;
use crate::explorer::{DropPlace, TakesDrops as _};
use crate::recycle_bin::{RecycleBin, RecycleEvent};
use crate::settings::SettingsStore;
use crate::theme;

pub(super) struct RecyclePage {
    pub(super) view: Entity<RecycleBin>,
    /// Tab that owns the page.
    pub(super) owner: super::pages::Owner,
    /// "Open folders in Iris" showed it after ending File Explorer's launcher (#285), with the
    /// mark's place in order: a File Explorer window on the Recycle Bin that comes anyway shows
    /// here once (`Workspace::merge_early`). Goes with the page.
    pub(super) early: Option<u64>,
    _events: Subscription,
}

impl Workspace {
    /// Whether the active tab is showing the Recycle Bin.
    pub(super) fn recycle_open(&self) -> bool {
        self.pages
            .recycle
            .as_ref()
            .is_some_and(|p| self.shows(&p.owner))
    }

    /// Switches to the tab that already has it open, otherwise opens it in a new or the current tab.
    pub(super) fn open_recycle(
        &mut self,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self.pages.recycle.as_ref().map(|p| p.owner.clone());
        if self.go_to_page(existing.as_ref(), window, cx) {
            return;
        }
        if new_tab {
            self.open_page_tab(window, cx);
        } else {
            self.clear_pages_here();
        }
        self.show_recycle(new_tab, window, cx);
        let view = self.active_view().clone();
        if view.update(cx, |e, _| {
            e.enter_page(iris_core::NavPage::RecycleBin, new_tab)
        }) {
            self.note_navigation(view.entity_id(), cx);
        }
    }

    /// Shows the Recycle Bin page over the active tab (`new_tab`: the tab was opened for it).
    /// The history is the caller's: this only draws the page.
    pub(super) fn show_recycle(
        &mut self,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shell = Arc::clone(&self.services.shell);
        let fs = Arc::clone(&self.services.fs);
        let view = cx.new(|cx| RecycleBin::new(shell, Some(fs), window, cx));
        let runner = self.active_view().downgrade();
        view.update(cx, |page, _| page.set_runner(runner));
        let events = cx.subscribe_in(&view, window, Self::on_recycle_event);
        self.pages.recycle = Some(RecyclePage {
            view,
            owner: self.owner_here(new_tab, cx),
            early: None,
            _events: events,
        });
        cx.notify();
    }

    pub(super) fn focus_recycle_search(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(page) = self
            .pages
            .recycle
            .as_ref()
            .filter(|page| self.shows(&page.owner))
        else {
            return false;
        };
        page.view.update(cx, |bin, cx| bin.focus_search(window, cx));
        true
    }

    pub(super) fn search_computer_from_recycle(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(page) = self
            .pages
            .recycle
            .as_ref()
            .filter(|page| self.shows(&page.owner))
        else {
            return false;
        };
        if let Some(query) = page.view.read(cx).computer_search_query(cx) {
            self.open_file_search_tab(self.current_dir(cx), query, window, cx);
        }
        true
    }

    pub(super) fn recycle_focus(&self, cx: &App) -> Option<gpui::FocusHandle> {
        use gpui::Focusable as _;
        self.pages.recycle.as_ref().map(|p| p.view.focus_handle(cx))
    }

    pub(super) fn close_recycle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = self.pages.recycle.take() {
            self.dismiss_page(&page.owner, window, cx);
        }
    }

    fn on_recycle_event(
        &mut self,
        source: &Entity<RecycleBin>,
        event: &RecycleEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RecycleEvent::Close => self.close_recycle(window, cx),
            RecycleEvent::Changed => self.refresh_disk_space(cx),
            RecycleEvent::Purged { paths, removed } => {
                if let Some(page) = self
                    .pages
                    .recycle
                    .as_ref()
                    .filter(|page| &page.view == source)
                    && let Some(pane) = self
                        .tabs
                        .iter()
                        .flat_map(|tab| tab.panes.iter())
                        .find(|pane| pane.view.entity_id() == page.owner.view)
                {
                    pane.view.update(cx, |explorer, cx| {
                        explorer.look_delete_finished(
                            paths,
                            if *removed { paths } else { &[] },
                            cx,
                        );
                    });
                }
            }
            RecycleEvent::Properties(item) => {
                let services = self.services.clone();
                let item = item.clone();
                cx.defer(move |cx| {
                    crate::properties::open_recycled(services, item, cx);
                });
            }
            RecycleEvent::OpenFolder(path) => {
                self.close_recycle(window, cx);
                let path = path.clone();
                self.active_view().update(cx, |explorer, cx| {
                    explorer.navigate(path, iris_core::NavKind::New, cx);
                });
            }
        }
    }

    /// Called before paint: closes the page once its tab is gone or has navigated elsewhere.
    pub(super) fn recycle_follow_navigation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = &self.pages.recycle else {
            return;
        };
        if !self.owner_alive(&page.owner, cx) {
            let refocus = self.active_view().entity_id() == page.owner.view
                && self
                    .recycle_focus(cx)
                    .is_some_and(|focus| focus.is_focused(window));
            self.pages.recycle = None;
            if refocus {
                self.focus_active(window, cx);
            }
        }
    }

    /// Reloads on window activation; another program may have changed the bin. A listing still
    /// running goes on rather than starting over (#660).
    pub(super) fn recycle_refresh(&self, cx: &mut App) {
        if let Some(page) = &self.pages.recycle {
            page.view.update(cx, RecycleBin::refresh);
        } else {
            crate::recycle_bin::RecycleCatalog::on_activation(
                std::sync::Arc::clone(&self.services.shell),
                cx,
            );
        }
    }

    #[cfg(test)]
    pub(crate) fn recycle_for_test(&self) -> Option<Entity<RecycleBin>> {
        self.pages.recycle.as_ref().map(|page| page.view.clone())
    }

    /// Settings changes repaint the workspace, so no notify is needed.
    pub(super) fn set_recycle_pinned(pinned: bool, cx: &mut App) {
        SettingsStore::global(cx).update(cx, |s, cx| s.update(|st| st.recycle_pinned = pinned, cx));
    }

    /// A deletion may need confirmation. Only offer it where the dialog can be shown.
    pub(super) fn accepts_recycle_drop(&self, bin: &RecyclePage, cx: &App) -> bool {
        let active = self.active_view();
        let view = active.read(cx);
        (active.entity_id() == bin.owner.view || self.page_icon(active.entity_id()).is_none())
            && !view.confirm_dialog.is_open()
            && !view.quick_look.open
            && bin.view.read(cx).accepts_file_drop(cx)
    }

    /// Recycle Bin page for the content area, or `None` when closed.
    pub(super) fn render_recycle_page(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, AnyElement)> {
        let page = self
            .pages
            .recycle
            .as_ref()
            .filter(|p| self.shows(&p.owner))?;
        let search = page
            .view
            .read(cx)
            .visible_search_box()
            .map(gpui::IntoElement::into_any_element);
        let pinned = SettingsStore::global(cx).read(cx).settings.recycle_pinned;
        let focus = self.recycle_focus(cx)?;
        let refresh = {
            let page = page.view.clone();
            crate::explorer::ghost_button(
                "refresh",
                Icon::Refresh,
                true,
                t!("nav.refresh"),
                move |_: &ClickEvent, _, cx| page.update(cx, RecycleBin::reload),
            )
            .into_any_element()
        };
        let (path, overlays) = self.active_view().clone().update(cx, |view, cx| {
            let path = view.render_virtual_path_row(
                focus,
                "recycle.title",
                Some(refresh),
                search,
                window,
                cx,
            );
            let overlays = view.render_recycle_overlays(window, cx);
            (path, overlays)
        });
        let accepts = self.accepts_recycle_drop(page, cx);
        let target = DropPlace::new(DropTarget::RecycleBin, Self::tab_target(&cx.weak_entity()))
            .key("recycle-page")
            .not_for_favorites();
        let pin = (!pinned).then(|| {
            crate::explorer::ghost_button(
                "recycle-pin",
                Icon::Pin,
                true,
                t!("sidebar.add_favorite"),
                |_: &ClickEvent, _: &mut Window, cx: &mut App| Self::set_recycle_pinned(true, cx),
            )
            .into_any_element()
        });
        let top_bar = self.virtual_toolbar(path, pin, window, cx);
        Some((
            top_bar,
            div()
                .id("recycle-page")
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(
                    // Same paper surface as the file list.
                    div()
                        .id("recycle-drop-surface")
                        .debug_selector(|| "recycle-drop-surface".to_owned())
                        .when(accepts, |d| d.drop_target(target))
                        .relative()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .mr(theme::paper_gap())
                        .mb(theme::paper_gap())
                        .rounded(theme::r_paper())
                        .bg(theme::paper())
                        .shadow(theme::elev_2())
                        .overflow_hidden()
                        .child(page.view.clone())
                        .children(overlays),
                )
                .into_any_element(),
        ))
    }
}

impl Workspace {
    /// Refresh (the button, F5, the menu) while the tab shows the page: lists the bin again, as the
    /// page's own F5 does, rather than the folder under it (#1881).
    pub(super) fn recycle_reload(&self, source: &Entity<crate::explorer::Explorer>, cx: &mut App) {
        let shown = self.pages.recycle.as_ref().filter(|p| {
            self.shows(&p.owner) && self.active_view().entity_id() == source.entity_id()
        });
        if let Some(page) = shown {
            page.view.update(cx, RecycleBin::reload);
        }
    }
}
