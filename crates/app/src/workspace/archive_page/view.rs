//! Folder chrome, virtualized lists and icon tiles for the archive tab.

use super::{
    ArchivePage,
    archive_tools::NameEncoding,
    navigation::{InputKind, Navigation},
};
use crate::{
    assets::Icon,
    components::{Button, ButtonVariant, Dropdown, DropdownChevron, DropdownOption},
    theme,
};
use gpui::{
    Anchor, AnyElement, ClickEvent, Context, MouseButton, MouseDownEvent, Render, Window, anchored,
    deferred, div, point, prelude::*, px,
};
use rust_i18n::t;

impl ArchivePage {
    #[expect(
        clippy::too_many_lines,
        reason = "describes the operation and its completion in one place"
    )]
    pub(super) fn toolbar(
        &self,
        split: bool,
        cx: &mut Context<Self>,
    ) -> (AnyElement, AnyElement, AnyElement) {
        use crate::explorer::{breadcrumb_chip, ghost_button};
        let idle = !self.reading
            && !self.opening
            && self.pending_add.is_none()
            && self.destination.is_none()
            && self.prompt.is_none();
        let navigation = div()
            .flex()
            .items_center()
            .gap(theme::s_4())
            .child(ghost_button(
                "archive-forward",
                Icon::ArrowRight,
                self.history.can_go_forward() && idle,
                t!("nav.forward"),
                cx.listener(|page, _: &ClickEvent, _, cx| {
                    page.step(false, cx);
                }),
            ))
            .child(ghost_button(
                "archive-up",
                Icon::ArrowUp,
                idle,
                t!("nav.up"),
                cx.listener(|page, _: &ClickEvent, window, cx| {
                    page.up(cx);
                    window.focus(&page.focus, cx);
                }),
            ))
            .child(ghost_button(
                "archive-refresh",
                Icon::Refresh,
                idle,
                t!("nav.refresh"),
                cx.listener(|page, _: &ClickEvent, window, cx| page.reload(None, window, cx)),
            ));
        let address_width = std::rc::Rc::clone(&self.address_width);
        let measure = gpui::canvas(
            move |b, window, _| {
                let prev = address_width.get();
                if (b.size.width - prev).abs() > px(0.5) {
                    address_width.set(b.size.width);
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full();
        let mut address = crate::explorer::address_field("archive-address", self.address.is_some())
            .debug_selector(|| "archive-address".to_owned())
            .overflow_hidden()
            .child(measure)
            .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                if page.address.is_none()
                    && page.prompt.is_none()
                    && page.destination.is_none()
                    && page.pending_add.is_none()
                {
                    page.edit_address(InputKind::Path, window, cx);
                }
            }));
        if let Some(input) = &self.address {
            address = address
                .child(div().flex_1().min_w_0().child(input.field.clone()))
                .when(input.kind == InputKind::Search, |address| {
                    address.child(
                        Button::new(
                            "archive-search-computer",
                            t!("scope.widen_computer").into_owned(),
                        )
                        .variant(ButtonVariant::Quiet)
                        .icon(Icon::Drive)
                        .disabled(self.modal_active())
                        .on_click(cx.listener(
                            |page, _: &ClickEvent, _, cx| {
                                page.search_computer(cx);
                            },
                        )),
                    )
                });
        } else {
            if let Some(parent) = self.path.parent() {
                for (i, (label, path)) in
                    iris_core::path::breadcrumbs(parent).into_iter().enumerate()
                {
                    address = address
                        .child(
                            breadcrumb_chip(("archive-outer-crumb", i), &label, false)
                                .window_control_area(gpui::WindowControlArea::Client)
                                .child(label)
                                .on_click(cx.listener(move |page, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    if page.prompt.is_none()
                                        && page.destination.is_none()
                                        && page.pending_add.is_none()
                                    {
                                        cx.emit(Navigation::Leave(path.clone(), None));
                                    }
                                })),
                        )
                        .child(crate::assets::tinted(
                            Icon::ChevronRight,
                            theme::s_12(),
                            theme::text_muted(),
                        ));
                }
            }
            let root = self.path.file_name().unwrap_or_default().to_string_lossy();
            let mut target = String::new();
            for (i, label) in std::iter::once(root.as_ref())
                .chain(self.folder.split('/').filter(|s| !s.is_empty()))
                .enumerate()
            {
                if i > 0 {
                    if !target.is_empty() {
                        target.push('/');
                    }
                    target.push_str(label);
                    address = address.child(crate::assets::tinted(
                        Icon::ChevronRight,
                        theme::s_12(),
                        theme::text_muted(),
                    ));
                }
                let target = target.clone();
                address = address.child(
                    self.drop_here(
                        breadcrumb_chip(("archive-crumb", i), label, target == self.folder)
                            .debug_selector(move || format!("archive-crumb-{i}"))
                            .window_control_area(gpui::WindowControlArea::Client),
                        target.clone(),
                        cx,
                    )
                    .when(target == self.folder, |d| {
                        d.flex_none().max_w(theme::scaled_px(240.))
                    })
                    .child(label.to_owned())
                    .on_click(cx.listener(
                        move |page, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            if page.prompt.is_none()
                                && page.destination.is_none()
                                && page.pending_add.is_none()
                            {
                                if target == page.folder {
                                    page.edit_address(InputKind::Path, window, cx);
                                } else {
                                    page.move_to(target.clone(), cx);
                                    window.focus(&page.focus, cx);
                                }
                            }
                        },
                    )),
                );
            }
        }
        let extract = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_4())
            .child(self.search_button(cx))
            .child(ghost_button(
                "archive-extract",
                Icon::Extract,
                idle,
                t!("op.extract"),
                cx.listener(|page, _: &ClickEvent, window, cx| {
                    page.pick_destination(None, window, cx);
                }),
            ))
            .child(ghost_button(
                "archive-split",
                Icon::Split,
                idle,
                if split {
                    t!("ctx.split_off")
                } else {
                    t!("ctx.split_on")
                },
                cx.listener(|page, _: &ClickEvent, _, cx| {
                    page.host.update(cx, |_, cx| {
                        cx.emit(crate::explorer::ExplorerEvent::ToggleSplit);
                    });
                }),
            ));
        (
            navigation.into_any_element(),
            address.into_any_element(),
            extract.into_any_element(),
        )
    }
}

fn encoding_label(code: u32) -> String {
    if code == 0 {
        return t!("archive.system_encoding").into_owned();
    }
    NameEncoding::OPTIONS
        .iter()
        .find(|(id, _)| *id == code)
        .map_or_else(|| format!("CP {code}"), |(_, label)| label.to_string())
}

impl ArchivePage {
    fn encoding_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let open = self.show_encodings;
        let code = if self.encoding.0 == 0 {
            #[cfg(windows)]
            {
                // SAFETY: GetACP takes no arguments and reads the current ANSI code page.
                unsafe { windows::Win32::Globalization::GetACP() }
            }
            #[cfg(not(windows))]
            {
                0
            }
        } else {
            self.encoding.0
        };
        let toggle = Button::new("archive-encoding", encoding_label(code))
            .key_stop()
            .disabled(self.reading || self.opening || self.sorting)
            .on_click(cx.listener(|page, _: &ClickEvent, _, cx| {
                page.show_encodings = !page.show_encodings;
                cx.notify();
            }));
        let mut picker = div()
            .relative()
            .flex_none()
            .child(toggle.into_div().child(DropdownChevron(open)));
        if open {
            let viewport = window.viewport_size();
            picker = picker.child(
                deferred(
                    anchored().position(point(px(0.), px(0.))).child(
                        div()
                            .id("archive-encoding-scrim")
                            .w(viewport.width)
                            .h(viewport.height)
                            .occlude()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|page, _: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    page.show_encodings = false;
                                    window.focus(&page.focus, cx);
                                    cx.notify();
                                }),
                            ),
                    ),
                )
                .with_priority(1),
            );
        }
        if let Some(((), frame)) = self.encoding_motion.frame(open.then_some(()), window, cx) {
            let choices = NameEncoding::OPTIONS;
            let options = choices.iter().enumerate().fold(
                Dropdown::new("archive-encoding-options", choices.len())
                    .label(t!("archive.encoding").into_owned())
                    .in_window()
                    .scrolls(true)
                    .w(theme::scaled_px(225.))
                    .max_h(window.viewport_size().height * 0.55),
                |menu, (ix, &(code, _))| {
                    menu.child(
                        DropdownOption::new(
                            ("archive-codepage", code as usize),
                            encoding_label(code),
                        )
                        .selected(self.encoding.0 == code)
                        .position(ix, choices.len())
                        .on_click(cx.listener(
                            move |page, _: &ClickEvent, window, cx| {
                                page.show_encodings = false;
                                window.focus(&page.focus, cx);
                                if page.encoding.0 != code {
                                    page.encoding = NameEncoding(code);
                                    page.reload(None, window, cx);
                                }
                                cx.notify();
                            },
                        )),
                    )
                },
            );
            picker = picker.child(
                div().absolute().top_0().right_0().child(
                    deferred(
                        anchored()
                            .anchor(Anchor::BottomRight)
                            .snap_to_window_with_margin(theme::s_8())
                            .child(frame.panel(options, true)),
                    )
                    .with_priority(2),
                ),
            );
        }
        picker.into_any_element()
    }
}

impl Render for ArchivePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.list.read(cx).selection.len();
        let item_count = if chosen > 1 {
            t!(
                "archive.selection_count",
                selected = chosen,
                count = self.rows().len()
            )
            .into_owned()
        } else {
            tn!("info.items", self.rows().len()).into_owned()
        };
        let mut footer = div()
            .flex_none()
            .h(theme::h_ctx())
            .flex()
            .items_center()
            .px(theme::s_12())
            .gap(theme::s_4())
            .child(
                div()
                    .flex_1()
                    .text_color(theme::text_muted())
                    .text_size(theme::fs_12())
                    .child(item_count),
            );
        footer = footer.child(
            Button::new("archive-test", t!("archive.test").into_owned())
                .disabled(self.opening || self.reading)
                .on_click(cx.listener(|page, _: &ClickEvent, window, cx| {
                    page.work(super::transfer::Retry::Test, window, cx);
                })),
        );
        let view_switcher = self.list.update(cx, |list, cx| {
            list.render_view_switcher(window, cx).into_any_element()
        });
        let footer = footer
            .child(self.encoding_picker(window, cx))
            .child(view_switcher);
        self.drop_here(div().id("archive-page"), self.folder.clone(), cx)
            .relative()
            .on_key_down(cx.listener(Self::key))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .mr(theme::paper_gap())
            .mb(theme::paper_gap())
            .rounded(theme::r_paper())
            .bg(theme::paper())
            .shadow(theme::elev_2())
            .overflow_hidden()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(self.list.clone()),
            )
            .child(footer)
            .children(
                self.work_meter
                    .as_ref()
                    .filter(|work| work.visible())
                    .map(|work| {
                        let verb = if self.notice.as_deref() == Some(t!("archive.adding").as_ref())
                        {
                            "op.compress"
                        } else {
                            "op.extract"
                        };
                        div()
                            .absolute()
                            .bottom(theme::h_ctl() + theme::s_8())
                            .right(theme::s_8())
                            .child(crate::explorer::Explorer::op_toast(&work.view, verb, cx))
                    }),
            )
    }
}
