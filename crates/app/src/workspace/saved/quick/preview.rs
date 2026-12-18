//! Read-only preview of saved tabs. Paths come from the snapshot, never the filesystem.
use super::{WorkspaceStore, WorkspacesPanel};
use crate::workspace::tab_preview::Placement;
use crate::{
    assets::Icon,
    settings::{SessionPage, SessionTab},
    theme,
};
use gpui::{
    AnyElement, Bounds, Context, Pixels, Point, ScrollHandle, Stateful, Task, Window, div, point,
    prelude::*, svg,
};
use rust_i18n::t;
use std::{cell::Cell, rc::Rc, time::Duration};

#[derive(Default)]
pub(super) struct Preview {
    visible: bool,
    hovered: Option<usize>,
    row: Option<(usize, String, Pixels)>,
    pending: Option<Task<()>>,
    placement: Option<Placement>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    scroll: ScrollHandle,
    bar: crate::scrollbar::ScrollbarDrag,
}

impl Preview {
    fn pose(
        &mut self,
        menu: Bounds<Pixels>,
        tabs: &[SessionTab],
        open: bool,
        window: &Window,
        cx: &gpui::App,
    ) -> Option<(crate::workspace::tab_preview::Pose, Pixels)> {
        let (index, _, top) = self.row.as_ref()?;
        let x = menu.left();
        let width = menu.size.width;
        let gap = theme::s_4();
        let right = window.viewport_size().width - x - width;
        let left = x > right;
        let available = if left { x } else { right } - gap - theme::s_8();
        let card_w = theme::scaled_px(310.).min(available.max(theme::scaled_px(132.)));
        let card_x = if left {
            x - gap - card_w
        } else {
            x + width + gap
        };
        let padding = theme::s_6()
            + if theme::acrylic() {
                gpui::px(1.)
            } else {
                Pixels::ZERO
            };
        let header = theme::scaled_px(26.);
        let list_height = (tabs
            .iter()
            .map(|tab| tab_height(tab) + theme::s_2())
            .sum::<Pixels>()
            - theme::s_2())
        .max(theme::h_row())
        .min(super::list_limit(window, true));
        let height = list_height + header + padding * 2.;
        let menu_top = menu.top();
        let y = if *index == 0 {
            menu_top
        } else {
            (*top - padding).max(menu_top)
        };
        let y = y
            .min(window.viewport_size().height - height - theme::s_8())
            .max(theme::s_8());
        let shift = if left { theme::s_12() } else { -theme::s_12() };
        let pose = Placement::follow(
            &mut self.placement,
            Bounds::new(point(card_x, y), gpui::size(card_w, height)),
            point(shift, Pixels::ZERO),
            open,
            window,
            cx,
        );
        if !open && pose.opacity <= 0. {
            self.placement = None;
            return None;
        }
        let list_height = (pose.bounds.size.height - header - padding * 2.).max(Pixels::ZERO);
        Some((pose, list_height))
    }

    fn show(&mut self, ix: usize, name: String, top: Pixels) {
        if !self.visible || self.row.as_ref().is_none_or(|(old, _, _)| *old != ix) {
            self.scroll.set_offset(Point::default());
        }
        self.visible = true;
        self.row = Some((ix, name, top));
    }

    pub(super) fn contains(&self, pos: Point<Pixels>) -> bool {
        self.visible && (self.bounds.get().contains(&pos) || self.bar.is_dragging())
    }
}

impl WorkspacesPanel {
    pub(in crate::workspace::saved) fn clear_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(q) = &mut self.quick {
            q.preview.pending = None;
            q.preview.hovered = None;
            if std::mem::take(&mut q.preview.visible) {
                cx.notify();
            }
        }
    }

    pub(in crate::workspace::saved) fn preview_trigger(
        row: Stateful<gpui::Div>,
        ix: usize,
        name: &str,
        cx: &Context<Self>,
    ) -> Stateful<gpui::Div> {
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let measured = Rc::clone(&bounds);
        let name = name.to_owned();
        row.relative()
            .child(
                gpui::canvas(move |b, _, _| measured.set(b), |_, (), _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_hover(cx.listener(move |panel, &over: &bool, window, cx| {
                let Some(q) = &mut panel.quick else { return };
                if !over {
                    // A different row can receive enter before this row receives leave.
                    if q.preview.hovered == Some(ix) {
                        q.preview.hovered = None;
                        panel.delay_preview_close(window, cx);
                    }
                    return;
                }
                if panel.leaving || panel.renaming.is_some() {
                    return;
                }
                q.preview.hovered = Some(ix);
                if q.preview.visible {
                    q.preview.pending = None;
                    q.preview.show(ix, name.clone(), bounds.get().top());
                    cx.notify();
                    return;
                }
                let name = name.clone();
                let bounds = Rc::clone(&bounds);
                q.preview.pending = Some(cx.spawn_in(window, async move |panel, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(160))
                        .await;
                    let _ = panel.update_in(cx, |panel, window, cx| {
                        if panel.leaving
                            || panel.renaming.is_some()
                            || !bounds.get().contains(&window.mouse_position())
                        {
                            return;
                        }
                        let Some(q) = &mut panel.quick else { return };
                        q.preview.show(ix, name, bounds.get().top());
                        cx.notify();
                    });
                }));
            }))
    }

    fn delay_preview_close(&mut self, window: &Window, cx: &Context<Self>) {
        let Some(q) = &mut self.quick else { return };
        q.preview.pending = None;
        if !q.preview.visible {
            return;
        }
        q.preview.pending = Some(cx.spawn_in(window, async move |panel, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                if panel
                    .quick
                    .as_ref()
                    .is_some_and(|q| !q.preview.contains(window.mouse_position()))
                {
                    panel.clear_preview(cx);
                }
            });
        }));
    }

    pub(super) fn preview_card(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let quick = self.quick.as_mut()?;
        let preview = &mut quick.preview;
        let (index, name, _) = preview.row.as_ref()?;
        let name = name.clone();
        let open = preview.visible && !self.leaving;
        if !open && preview.placement.is_none() {
            return None;
        }
        let store = WorkspaceStore::global(cx);
        let saved = store
            .read(cx)
            .workspaces()
            .list()
            .get(*index)
            .filter(|s| s.name == name)?;
        let rows = saved
            .tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| preview_tab(tab, i, i == saved.active));
        let (pose, list_height) = preview.pose(quick.menu.get(), &saved.tabs, open, window, cx)?;
        let header = theme::scaled_px(26.);
        let bounds = Rc::clone(&preview.bounds);
        let owner = quick.owner.clone();
        let card = theme::popover_surface(
            div()
                .id("workspace-preview")
                .debug_selector(|| "workspace-preview".to_owned()),
        )
        .w(pose.bounds.size.width)
        .h(pose.bounds.size.height)
        .opacity(pose.opacity)
        .overflow_hidden()
        .p(theme::s_6())
        .occlude()
        .on_hover(cx.listener(move |panel, &over: &bool, window, cx| {
            if over {
                if let Some(q) = &mut panel.quick {
                    q.preview.pending = None;
                }
            } else if panel
                .quick
                .as_ref()
                .is_some_and(|q| q.preview.hovered.is_none())
            {
                panel.delay_preview_close(window, cx);
            }
            let _ = owner.update(cx, |ws, cx| ws.workspace_hover(over, None, window, cx));
        }))
        .child(
            gpui::canvas(move |b, _, _| bounds.set(b), |_, (), _, _| {})
                .absolute()
                .inset_0(),
        )
        .child(
            theme::type_panel_label(
                div()
                    .px(theme::s_8())
                    .h(header)
                    .line_height(header)
                    .truncate(),
            )
            .child(name.clone()),
        )
        .child(
            div()
                .relative()
                .child(
                    div()
                        .id("workspace-preview-scroll")
                        .debug_selector(|| "workspace-preview-scroll".to_owned())
                        .h(list_height)
                        .overflow_y_scroll()
                        .track_scroll(&preview.scroll)
                        .flex()
                        .flex_col()
                        .gap(theme::s_2())
                        .children(rows),
                )
                .child(crate::scrollbar::scrollbar(
                    preview.scroll.clone(),
                    Rc::clone(&preview.bar),
                )),
        );
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(pose.bounds.origin)
                    .snap_to_window_with_margin(theme::s_8())
                    .child(if open {
                        card.into_any_element()
                    } else {
                        crate::motion::inert(card)
                    }),
            )
            .with_priority(5)
            .into_any_element(),
        )
    }
}

fn tab_height(tab: &SessionTab) -> Pixels {
    (theme::scaled_px(18.) * tab.panes.len().max(1) as f32 + theme::s_8()).max(theme::h_row())
}

fn preview_tab(tab: &SessionTab, ix: usize, active: bool) -> impl IntoElement + use<> {
    let (icon, labels) = match tab.page {
        Some(SessionPage::Settings) => (Icon::Settings, vec![t!("settings.title").into_owned()]),
        Some(SessionPage::Recycle) => (Icon::Trash, vec![t!("recycle.title").into_owned()]),
        None if tab.home => (Icon::KfHome, vec![t!("home.title").into_owned()]),
        None => (
            if tab.panes.len() > 1 {
                Icon::Split
            } else {
                Icon::Folder
            },
            tab.panes
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
        ),
    };
    let selected = tab.active_pane;
    div()
        .debug_selector(move || format!("workspace-preview-tab-{ix}"))
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::s_8())
        .h(tab_height(tab))
        .px(theme::s_8())
        .py(theme::s_4())
        .rounded(theme::r_8())
        .when(active, |d| d.bg(theme::signal_wash()))
        .child(
            svg()
                .path(icon.path())
                .size(theme::icon())
                .flex_none()
                .text_color(theme::text_muted()),
        )
        .child(div().flex_1().min_w_0().flex().flex_col().children(
            labels.into_iter().enumerate().map(move |(pane, label)| {
                div()
                    .debug_selector(move || format!("workspace-preview-pane-{ix}-{pane}"))
                    .text_size(theme::fs_12())
                    .line_height(theme::scaled_px(18.))
                    .text_color(if pane == selected {
                        theme::text()
                    } else {
                        theme::text_subtle()
                    })
                    .id(("preview-path", ix * 2 + pane))
                    .truncate()
                    .text_ellipsis_start()
                    .tooltip(crate::workspace::tooltip(label.clone()))
                    .child(label)
            }),
        ))
        .when(tab.pinned, |d| {
            d.child(
                svg()
                    .path(Icon::Pin.path())
                    .size(theme::icon_sm())
                    .flex_none()
                    .text_color(theme::text_muted()),
            )
        })
}
