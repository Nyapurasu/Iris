//! Workspace button and its non-modal quick switcher.
use super::{Workspace, WorkspaceStore, WorkspacesPanel, workspace_label_of, workspaces_control};
use crate::{components::IconButtonSize, theme};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, MouseDownEvent, Pixels, WeakEntity, Window, div,
    prelude::*, px,
};
use rust_i18n::t;
use std::{cell::Cell, rc::Rc, time::Duration};

mod label;
mod preview;
pub(in crate::workspace) use label::LabelMotion;

const OPEN_DELAY_MS: u64 = 360;

pub(super) fn list_limit(window: &Window, quick: bool) -> Pixels {
    let rows = if quick { 7. } else { 9. };
    ((theme::h_row() + theme::s_2()) * rows - theme::s_2())
        .min((window.viewport_size().height - theme::scaled_px(120.)).max(theme::h_row()))
}

pub(super) struct Quick {
    motion: crate::motion::DropdownMotion<()>,
    preview: preview::Preview,
    pub(super) owner: WeakEntity<Workspace>,
    button: Bounds<Pixels>,
    menu: Rc<Cell<Bounds<Pixels>>>,
    horizontal: bool,
}

pub(in crate::workspace) fn button(
    owner: WeakEntity<Workspace>,
    name: Option<String>,
    compact: bool,
    frame: Option<label::Frame>,
) -> gpui::Stateful<gpui::Div> {
    let horizontal = frame.is_some();
    let title = t!("workspaces.title").into_owned();
    let label = name
        .as_deref()
        .map_or_else(|| title.clone(), |s| crate::a11y::item_label(&title, &[s]));
    let size = if compact {
        IconButtonSize::Large
    } else {
        IconButtonSize::Compact
    };
    let control = workspaces_control(owner.clone(), size, label);
    let control = if horizontal {
        control
    } else {
        control.key_stop()
    };
    let bounds = Rc::new(Cell::new(Bounds::default()));
    let measured = Rc::clone(&bounds);
    control
        .into_div()
        .relative()
        .when_some(frame, |d, frame| {
            let d = d
                .h(theme::h_ctl_sm())
                .w(frame.width)
                .overflow_hidden()
                .rounded(theme::r_8());
            if frame.opacity <= 0. {
                return d;
            }
            let inset = (theme::h_ctl_sm() - theme::icon()) * 0.5;
            d.justify_start()
                .gap(theme::s_6() * frame.opacity)
                .px(inset + (theme::s_8() - inset) * frame.opacity)
                .children(workspace_label_of(frame.name).map(|label| label.opacity(frame.opacity)))
        })
        .when(!compact && !horizontal, |d| {
            d.w_auto()
                .min_w_0()
                .max_w_full()
                .h(theme::h_ctl_sm())
                .rounded(theme::r_8())
                .justify_start()
                .gap(theme::s_6())
                .px(theme::s_8())
                .child(workspace_label_of(name).unwrap_or_else(|| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_subtle())
                        .child(title)
                }))
        })
        .child(
            gpui::canvas(move |b, _, _| measured.set(b), |_, (), _, _| {})
                .absolute()
                .inset_0(),
        )
        .on_hover(move |&over: &bool, window, cx| {
            let anchor = over.then(|| Quick {
                owner: owner.clone(),
                button: bounds.get(),
                menu: Rc::default(),
                motion: crate::motion::DropdownMotion::default(),
                preview: preview::Preview::default(),
                horizontal,
            });
            let _ = owner.update(cx, |ws, cx| {
                ws.workspace_hover(over, anchor, window, cx);
            });
        })
}

impl Workspace {
    fn workspace_hover(
        &mut self,
        over: bool,
        anchor: Option<Quick>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saved.hover = None;
        if over && self.saved.panel.is_some() {
            return;
        }
        // The preview's hover listener already holds the panel mutably.
        // Inspect its quick state only in the delayed callback below.
        if !over && self.saved.panel.is_none() {
            return;
        }
        self.saved.hover = Some(cx.spawn_in(window, async move |ws, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(if over {
                    OPEN_DELAY_MS
                } else {
                    200
                }))
                .await;
            let _ = ws.update_in(cx, |ws, window, cx| {
                if over {
                    if let Some(anchor) = anchor
                        && anchor.button.contains(&window.mouse_position())
                        && anchor.horizontal == ws.tabs_horizontal(cx)
                        && !cx.has_active_drag()
                    {
                        ws.show_workspaces(Some(anchor), window, cx);
                    }
                } else if let Some((panel, _)) = &ws.saved.panel
                    && let Some(quick) = &panel.read(cx).quick
                    && !quick.button.contains(&window.mouse_position())
                    && !quick.menu.get().contains(&window.mouse_position())
                    && !quick.preview.contains(window.mouse_position())
                    && !panel.read(cx).list_bar.is_dragging()
                    && panel.read(cx).renaming.is_none()
                {
                    panel.update(cx, WorkspacesPanel::close);
                }
            });
        }));
    }

    pub(in crate::workspace) fn quick_visible(&self, cx: &App) -> bool {
        self.saved
            .panel
            .as_ref()
            .is_some_and(|(p, _)| p.read(cx).quick.is_some())
    }

    pub(in crate::workspace) fn workspace_key(&mut self, key: &str, cx: &mut Context<Self>) {
        self.saved.hover = None;
        if self.quick_visible(cx)
            && let Some((panel, _)) = &self.saved.panel
            && panel.read(cx).renaming.is_none()
        {
            panel.update(cx, WorkspacesPanel::close);
            if key == "escape" {
                cx.stop_propagation();
            }
        }
    }
}

impl WorkspacesPanel {
    pub(super) fn undo_row(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (_, saved) = self.deleted.last()?;
        let message = t!("workspaces.deleted", name = saved.name.as_str()).into_owned();
        Some(
            div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .px(theme::s_8())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(theme::fs_12())
                        .child(message),
                )
                .child(
                    crate::components::Button::new("workspace-undo", t!("toast.undo").into_owned())
                        .key_stop()
                        .on_click(cx.listener(|panel, _: &ClickEvent, _, cx| {
                            if let Some((index, saved)) = panel.deleted.pop() {
                                WorkspaceStore::global(cx).update(cx, |store, cx| {
                                    store.update(|w| w.restore(index, saved), cx)
                                });
                                cx.notify();
                            }
                        })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn quick_menu(
        &mut self,
        list: impl IntoElement,
        undo: Option<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(quick) = &self.quick else {
            return div().into_any_element();
        };
        let Some(((), frame)) = quick
            .motion
            .frame((!self.leaving).then_some(()), window, cx)
        else {
            return div().into_any_element();
        };
        let b = quick.button;
        let menu = Rc::clone(&quick.menu);
        let owner = quick.owner.clone();
        let margin = theme::s_8();
        let width =
            theme::scaled_px(360.).min((window.viewport_size().width - margin * 2.).max(px(0.)));
        // Put the action column to the right of the entire button's vertical projection.
        let x = if quick.horizontal {
            b.right() + theme::scaled_px(144.) - width
        } else {
            b.right() + theme::s_4()
        }
        .clamp(
            margin,
            (window.viewport_size().width - margin - width).max(margin),
        );
        let y = if quick.horizontal {
            b.bottom() + theme::s_4()
        } else {
            b.top()
        };
        let preview = self.preview_card(window, cx);
        let card = theme::popover_surface(
            div()
                .id("workspace-quick")
                .debug_selector(|| "workspace-quick".to_owned()),
        )
        .w(width)
        .flex()
        .flex_col()
        .gap(theme::s_4())
        .p(theme::s_6())
        .occlude()
        .on_hover(move |&over: &bool, window, cx| {
            let _ = owner.update(cx, |ws, cx| ws.workspace_hover(over, None, window, cx));
        })
        .on_mouse_down_out(cx.listener(move |panel, e: &MouseDownEvent, _, cx| {
            if !b.contains(&e.position)
                && !panel
                    .quick
                    .as_ref()
                    .is_some_and(|q| q.preview.contains(e.position))
            {
                panel.close(cx);
            }
        }))
        .child(
            gpui::canvas(move |bounds, _, _| menu.set(bounds), |_, (), _, _| {})
                .absolute()
                .inset_0(),
        )
        .child(list)
        .children(undo);
        let menu = gpui::deferred(
            gpui::anchored()
                .position(gpui::point(x, y))
                .snap_to_window_with_margin(margin)
                .child(frame.panel(card, false)),
        )
        .with_priority(4);
        div()
            .absolute()
            .size_0()
            .child(menu)
            .children(preview)
            .into_any_element()
    }
}
