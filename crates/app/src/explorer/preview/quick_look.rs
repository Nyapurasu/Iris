//! Quick Look: the card over the dimmed window, its title bar and its stage, where
//! images zoom and pan, PDF pages and slides turn, and text reads like an editor.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Bounds, ClickEvent, Context, DispatchPhase, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderImage, ScrollEvent, ScrollStrategy,
    SharedString, Window, anchored, canvas, deferred, div, img, point, prelude::*, px,
    uniform_list,
};
use iris_core::Entry;
use iris_core::filetype::{FileKind, file_kind, known_kind};
use iris_core::format::{format_size, type_label};
use iris_core::text::TextEncoding;
use rust_i18n::t;

use super::super::{AppEvent, kind_icon};
use super::load::gzip_summary;
use super::pane::{PreviewEvent, PreviewPane, archive_summary, media_placeholder};
use super::zoom::{
    DOC_ZOOM_NORMAL, actual_size, fit_rect, pinch_notches, shown_rect, wheel_notches,
};
use super::{PageTurn, PdfView, Preview, PreviewBody};
use crate::a11y::A11yExt as _;
use crate::media::{MediaKey, MediaStore};
use crate::theme::{self, UiFont as _};

// Lay out the fading rows after Explorer has returned its render tree, so the rows can
// read the same model as the interactive uniform list.
#[derive(gpui::IntoElement)]
struct FadingNeighborRows {
    pane: gpui::Entity<PreviewPane>,
    range: std::ops::Range<usize>,
    selected: Option<usize>,
    top: Pixels,
}

impl gpui::RenderOnce for FadingNeighborRows {
    fn render(self, _: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        let rows = self.pane.update(cx, |pane, cx| {
            pane.render_neighbor_rows(self.range, self.selected, false, cx)
        });
        div()
            .absolute()
            .left_0()
            .right_0()
            .top(self.top)
            .flex()
            .flex_col()
            .children(rows)
    }
}

impl PreviewPane {
    /// Quick Look: a large card over the dimmed window. Images and PDFs sit edge to edge on a
    /// stage. The title bar names the item and holds its actions. File navigation is in the
    /// lower-right corner.
    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    pub(in crate::explorer) fn render_quick_look(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let leaving = match &self.props.look_leaving {
            _ if self.props.look_open => None,
            Some(id) if crate::motion::enabled() => Some(id.clone()),
            Some(_) | None => return None,
        };
        if self.props.empty_after_delete {
            return Some(Self::render_deleted_look(window, leaving, cx));
        }
        self.follow_neighbor_selection(window, cx);
        self.text_selection.begin_frame();
        let preview = self.preview.as_ref()?;
        let viewport = window.viewport_size();
        // A video in fullscreen: the picture over the whole window, nothing else of Quick Look.
        if leaving.is_none()
            && self.video_fullscreen()
            && let Some(player) = self.video_player(preview, px(0.), cx)
        {
            return Some(
                deferred(
                    anchored().position(point(px(0.), px(0.))).child(
                        div()
                            .id("ql-video-full")
                            .debug_selector(|| "ql-video-full".into())
                            .occlude()
                            .w(viewport.width)
                            .h(viewport.height)
                            .bg(theme::video_stage())
                            .on_scroll(|_, _, cx| cx.stop_propagation())
                            .child(player),
                    ),
                )
                .with_priority(2)
                .into_any_element(),
            );
        }
        let size = look_card(viewport);
        if let Some(media) = MediaStore::existing(cx) {
            let id = cx.entity_id();
            media.update(cx, |media, cx| {
                media.drawing(window.window_handle().window_id(), id, cx);
            });
        }
        // What the title bar says (type, size, pages...), read after the name.
        let meta = crate::a11y::active().then(|| self.look_meta(preview));
        let card = div()
            .id("quick-look")
            .debug_selector(|| "quick-look".into())
            .a11y_lazy(gpui::Role::Dialog, || preview.entry.name.to_string())
            .when_some(meta, gpui::StatefulInteractiveElement::aria_description)
            // The keys stay with the list (the arrows move its cursor and the card follows), but
            // a screen reader reads the card while it is open, and the item under the cursor
            // again once it closes (#795).
            .when(
                leaving.is_none() && !self.props.look_dialog_open,
                gpui::StatefulInteractiveElement::a11y_focus_override,
            )
            .w(size.width)
            .h(size.height)
            .relative()
            .flex()
            .flex_col()
            .map(look_card_surface)
            .overflow_hidden()
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(self.quick_look_header(preview, cx))
            .child(self.quick_look_middle(preview, window, cx));
        if let Some(id) = leaving {
            // Dismissed: veil and card fade out together. The veil lets clicks through to the list
            // at once; only the card is covered.
            let veil = div()
                .w(viewport.width)
                .h(viewport.height)
                .flex()
                .items_center()
                .justify_center()
                .bg(theme::scrim_strong())
                .child(crate::motion::inert(card));
            return Some(
                deferred(anchored().position(point(px(0.), px(0.))).child(
                    gpui::AnimationExt::with_animation(veil, id, crate::motion::exit(), |el, t| {
                        crate::motion::slide_out(el, t, 0., 0.)
                    }),
                ))
                .with_priority(2)
                .into_any_element(),
            );
        }
        // The veil covers the whole window (sidebar and title bar too) and occludes everything
        // under it, so neither the wheel nor clicks reach the list behind.
        let veil = div()
            .id("quick-look-veil")
            .occlude()
            .w(viewport.width)
            .h(viewport.height)
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::scrim_strong())
            // The wheel belongs to Quick Look (it scrolls documents and zooms images); the list
            // must not scroll underneath.
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(PreviewEvent::CloseLook)))
            .child(crate::motion::appear(card, "quick-look-card", 0., crate::motion::SLIDE_LG));
        Some(
            deferred(
                anchored()
                    .position(point(px(0.), px(0.)))
                    .child(crate::motion::appear(veil, "quick-look-veil", 0., 0.)),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn render_deleted_look(
        window: &Window,
        leaving: Option<gpui::ElementId>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let viewport = window.viewport_size();
        let size = look_card(viewport);
        let card = div()
            .id("quick-look-empty")
            .debug_selector(|| "quick-look-empty".to_owned())
            .a11y(
                gpui::Role::Dialog,
                t!("preview.nothing_selected").into_owned(),
            )
            .w(size.width)
            .h(size.height)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme::s_12())
            .map(look_card_surface)
            .ui_font()
            .text_color(theme::text())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(t!("preview.nothing_selected").into_owned())
            .child(
                crate::components::Button::new(
                    "quick-look-close-empty",
                    t!("props.close").into_owned(),
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::CloseLook))),
            );
        let backdrop = div()
            .id("quick-look-veil")
            .w(viewport.width)
            .h(viewport.height)
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::scrim_strong());
        let veil = if let Some(id) = leaving {
            let veil = backdrop.child(crate::motion::inert(card));
            gpui::AnimationExt::with_animation(veil, id, crate::motion::exit(), |el, t| {
                crate::motion::slide_out(el, t, 0., 0.)
            })
            .into_any_element()
        } else {
            backdrop
                .occlude()
                .child(card)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(PreviewEvent::CloseLook)))
                .into_any_element()
        };
        deferred(anchored().position(point(px(0.), px(0.))).child(veil))
            .with_priority(2)
            .into_any_element()
    }

    fn follow_neighbor_selection(&mut self, window: &Window, cx: &gpui::App) {
        if !self.neighbors_visible || self.neighbor_drag.is_dragging() {
            return;
        }
        let base = self.neighbor_scroll.0.borrow().base_handle.clone();
        let now = cx.background_executor().now();
        if let Some((index, strategy)) = self.neighbor_reveal.take() {
            let size = base.bounds().size.height;
            if size <= px(0.) || !crate::motion::enabled() {
                self.neighbor_scroll.scroll_to_item_strict(index, strategy);
                self.neighbor_scroll_motion = None;
            } else {
                let row = neighbor_row_height();
                let limit = (row * self.props.position.1 as f32 - size).max(px(0.));
                let from = base.offset().y;
                let top = -row * index as f32;
                let target = if strategy == ScrollStrategy::Center {
                    top + (size - row) / 2.
                } else {
                    // Changing the preview should leave rows already in view in place.
                    from.clamp(top, top + (size - row).max(px(0.)))
                }
                .clamp(-limit, px(0.));
                self.neighbor_scroll_motion = (from != target).then_some((now, from, target));
            }
        }
        if let Some((start, from, target)) = self.neighbor_scroll_motion {
            let t = crate::motion::progress(
                now.saturating_duration_since(start),
                std::time::Duration::from_millis(165),
            );
            base.set_offset(point(
                px(0.),
                from + (target - from) * crate::motion::ease_out_soft(t),
            ));
            if t < 1. {
                window.request_animation_frame();
            } else {
                self.neighbor_scroll_motion = None;
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "describes the operation and its completion in one place"
    )]
    fn look_neighbors(
        &self,
        window: &Window,
        footer_height: Pixels,
        video: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (selected, count) = self.props.position;
        if !self.props.look_open || count == 0 {
            return None;
        }
        let width = neighbor_width(window);
        let interactive = self.neighbors_visible;
        let (opacity, moving) = self.neighbor_opacity(cx.background_executor().now());
        if moving {
            window.request_animation_frame();
        }
        let drawer = (interactive || opacity > 0.).then(|| {
            let base = self.neighbor_scroll.0.borrow().base_handle.clone();
            // The rail covers the stage. The count sits over its footer, outside the scroll
            // viewport so it never covers the last file.
            let viewport = div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom(footer_height)
                .overflow_hidden()
                .debug_selector(|| "ql-neighbor-viewport".into());
            let panel = div()
                .absolute()
                .right_0()
                .top_0()
                .bottom_0()
                .w(width)
                .debug_selector(move || {
                    if interactive {
                        "ql-neighbors"
                    } else {
                        "ql-neighbors-fading"
                    }
                    .to_owned()
                })
                .opacity(opacity)
                .overflow_hidden()
                .border_l_1()
                .border_color(theme::line())
                .bg(gpui::Rgba {
                    a: 0.86,
                    ..theme::overlay()
                })
                .ui_font()
                .text_size(theme::fs_12());
            if interactive {
                self.neighbor_highlight.target(selected.as_ref());
                let list = uniform_list(
                    "ql-neighbor-list",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        this.render_neighbor_rows(range, selected, true, cx)
                    }),
                )
                .with_fixed_item_size(gpui::size(width, neighbor_row_height()))
                .track_scroll(&self.neighbor_scroll)
                .size_full();
                panel
                    .id("ql-neighbors")
                    .occlude()
                    .a11y_list(|| t!("preview.nearby_items").into_owned(), count)
                    .child(
                        viewport
                            .child(self.neighbor_highlight.layer(base.clone()))
                            .child(list)
                            .child(crate::scrollbar::scrollbar(
                                base,
                                Rc::clone(&self.neighbor_drag),
                            )),
                    )
                    .into_any_element()
            } else {
                // Paint the same viewport during exit, without installing any scroll, click,
                // hover or accessibility targets over the player or other preview content.
                let row = neighbor_row_height();
                let offset = base.offset().y;
                let first = ((-offset / row).floor().max(0.) as usize).min(count);
                let end = (((base.bounds().size.height - offset) / row).ceil().max(0.) as usize)
                    .min(count);
                panel
                    .child(
                        viewport
                            .child(FadingNeighborRows {
                                pane: cx.entity(),
                                range: first..end,
                                selected,
                                top: offset + row * first as f32,
                            })
                            .child(crate::scrollbar::passive_scrollbar(
                                base,
                                Rc::clone(&self.neighbor_drag),
                            )),
                    )
                    .into_any_element()
            }
        });
        let edge_width = if interactive { width } else { theme::s_16() };
        let edge_bottom = if interactive {
            px(0.)
        } else if video {
            super::video::video_controls_height()
        } else {
            footer_height
        };
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .bottom_0()
                .children(drawer)
                .child(self.neighbor_edge(edge_width, edge_bottom, cx))
                .into_any_element(),
        )
    }

    fn neighbor_edge(&self, width: Pixels, bottom: Pixels, cx: &Context<Self>) -> impl IntoElement {
        let bounds = Rc::clone(&self.neighbor_bounds);
        let pane = cx.entity().downgrade();
        div()
            .id("ql-neighbor-edge")
            .debug_selector(|| "ql-neighbor-edge".to_owned())
            .absolute()
            .right_0()
            .top_0()
            .bottom(bottom)
            .w(width)
            .child(
                canvas(
                    move |b, window, cx| {
                        bounds.set(Some(b));
                        let over = b.contains(&window.mouse_position());
                        if let Some(pane) = pane.upgrade()
                            && pane.read(cx).neighbors_hovered != over
                        {
                            cx.defer(move |cx| {
                                pane.update(cx, |view, cx| view.update_neighbor_hover(over, cx));
                            });
                        }
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            )
    }

    fn render_neighbor_rows(
        &self,
        range: std::ops::Range<usize>,
        selected: Option<usize>,
        interactive: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let owner = self.neighbor_owner.upgrade();
        let scale = self.props.screen.1;
        let side = theme::icon_sm();
        let items: Vec<_> = range
            .clone()
            .map(|index| {
                owner
                    .as_ref()?
                    .read(cx)
                    .look_neighbor(index, self.props.page_offset, cx)
            })
            .collect();
        let keys: Vec<_> = items
            .iter()
            .flatten()
            .map(|(path, entry)| {
                MediaKey::windows_entry(entry, || path.clone(), f32::from(side), scale)
            })
            .collect();
        let images = MediaStore::existing(cx).map_or_else(Vec::new, |media| {
            if interactive {
                let id = cx.entity_id();
                media.update(cx, |media, cx| media.window_icons(id, &keys, cx))
            } else {
                let media = media.read(cx);
                keys.iter().map(|keys| media.window_icon(keys)).collect()
            }
        });
        let mut images = images.into_iter();
        range
            .zip(items)
            .map(|(index, item)| {
                let Some((path, entry)) = item else {
                    return div().h(neighbor_row_height()).into_any_element();
                };
                let name = &entry.name;
                let icon = file_visual(&entry, &path, images.next().flatten(), side);
                let current = selected == Some(index);
                let row = div()
                    .w_full()
                    .min_w_0()
                    .h(neighbor_row_height())
                    .flex_none()
                    .px(theme::s_8())
                    .flex()
                    .items_center()
                    .gap(theme::s_6())
                    .rounded(theme::r_4())
                    .relative()
                    .text_color(theme::text())
                    .when(current, |row| {
                        let look = crate::motion::Look {
                            fill: theme::active_tab_fill(),
                            line: Some(theme::line()),
                            radius: theme::r_4(),
                        };
                        row.when(!interactive || !self.neighbor_highlight.moving(), |row| {
                            row.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .rounded(look.radius)
                                    .bg(look.fill)
                                    .border_1()
                                    .border_color(theme::line()),
                            )
                        })
                        .when(interactive, |row| {
                            row.child(self.neighbor_highlight.mark(look))
                        })
                    })
                    .child(icon)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(SharedString::from(Arc::clone(name))),
                    );
                if !interactive {
                    return row.into_any_element();
                }
                row.id(("ql-neighbor", index))
                    .debug_selector(move || format!("ql-neighbor-{index}"))
                    .a11y_button(name.to_string())
                    .aria_selected(current)
                    .cursor_pointer()
                    .when(!current, |d| d.hover(|s| s.bg(theme::wash())))
                    .tooltip(crate::workspace::tooltip(name.to_string()))
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(PreviewEvent::LookSelect(index));
                        cx.stop_propagation();
                    }))
                    .into_any_element()
            })
            .collect()
    }
    /// The content and its file drawer share the stage below the title bar.
    pub(super) fn quick_look_middle(
        &self,
        preview: &Preview,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let video = self.look_player_ready(preview);
        let native_pages = self
            .props
            .office_preview
            .then(|| self.office_navigation.pages(&preview.path, cx))
            .flatten();
        let fallback = matches!(&preview.body, PreviewBody::Document(_)) && native_pages.is_none();
        let pages = native_pages.or_else(|| {
            fallback.then(|| super::office_native::Pages::document(&self.previewer.look_scroll))
        });
        let navigation_bottom = theme::s_4();
        let footer_height = navigation_bottom + look_position_height();
        // The seek track spans the player. Leave room beside its lower buttons for the overlaid
        // drawer and count, even while the drawer is fading.
        let buttons_right = if self.props.position.1 > 0 {
            neighbor_width(window)
        } else {
            px(0.)
        };
        let background = if video {
            theme::video_stage()
        } else {
            let fill = look_backdrop(preview);
            if theme::acrylic() {
                gpui::Rgba {
                    a: fill.a * 0.42,
                    ..fill
                }
            } else {
                fill
            }
        };
        div()
            .debug_selector(|| "ql-stage".into())
            .flex_1()
            .min_h_0()
            .relative()
            .mx(theme::s_8())
            .mt(theme::s_4())
            .mb(theme::s_8())
            .rounded(theme::r_8())
            .overflow_hidden()
            .bg(background)
            .when(native_pages.is_none(), |stage| {
                let body = self.quick_look_body(preview, buttons_right, window, cx);
                if fallback {
                    let scroll = self.previewer.look_scroll.clone();
                    let view = cx.entity().downgrade();
                    stage
                        .child(
                            div()
                                .size_full()
                                .pb(theme::h_ctl() + theme::s_24())
                                .child(body),
                        )
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |_, (), _, cx| {
                                    if Some(super::office_native::Pages::document(&scroll)) != pages
                                    {
                                        let _ = view.update(cx, |_, cx| cx.notify());
                                    }
                                },
                            )
                            .absolute()
                            .size_0(),
                        )
                } else {
                    stage.child(body)
                }
            })
            .children(super::office_native::overlay(
                preview,
                self.props.office_preview && self.props.look_open && !self.props.look_dialog_open,
                &self.office_navigation,
                true,
                cx.entity().downgrade(),
                cx,
            ))
            .children(self.video_note(preview, cx))
            .children(self.doc_zoom_chip(preview, cx))
            .child(Self::look_wheel_capture(cx))
            .children(pages.map(|pages| {
                let mut label = format!("{}/{}", pages.current + 1, pages.total);
                if pages.screens {
                    label.push_str(&t!("preview.screen_unit"));
                }
                Self::page_pill(
                    label,
                    (pages.current > 0, pages.current + 1 < pages.total),
                    [
                        ("ql-prev-office", t!("preview.prev_page").into_owned()),
                        ("ql-next-office", t!("preview.next_page").into_owned()),
                    ],
                    cx,
                )
            }))
            .children(self.look_neighbors(window, footer_height, video, cx))
            .when(self.props.position.1 > 0, |stage| {
                stage.child(self.quick_look_position(navigation_bottom, cx))
            })
    }

    /// Document zoom chip ("150%"), shown only while zoomed; a click goes back to 100%. Images
    /// have their own.
    pub(super) fn doc_zoom_chip(
        &self,
        preview: &Preview,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // A button on its own: its tooltip below it, as in a bar.
        use crate::workspace::TooltipBelowExt as _;
        if self.previewer.zoom.doc == DOC_ZOOM_NORMAL
            || matches!(
                preview.body,
                PreviewBody::Image { .. }
                    | PreviewBody::Loading(_)
                    | PreviewBody::Nothing
                    | PreviewBody::Gzip(_)
            )
        {
            return None;
        }
        let tip = SharedString::from(t!("preview.doc_zoom_tip").into_owned());
        Some(floating(
            div().id("ql-doc-zoom-pill").child(
                div()
                    .id("ql-doc-zoom")
                    .debug_selector(|| "ql-doc-zoom".into())
                    .a11y_button(tip.clone())
                    .h(theme::h_ctl())
                    .px(theme::s_12())
                    .flex()
                    .items_center()
                    .rounded(theme::R_FULL)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::wash_strong()).text_color(theme::text()))
                    .tooltip_below(tip)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.reset_doc_zoom(cx);
                    }))
                    .child(format!("{:.0}%", self.doc_zoom() * 100.)),
            ),
            true,
        ))
    }

    /// Quick Look's PDF page on the stage, with the page control. Zoomed past fitting, the page
    /// sits in a scroll view: the wheel scrolls it, then turns the page.
    pub(super) fn pdf_look(&self, view: &PdfView, cx: &mut Context<Self>) -> AnyElement {
        let controls = (view.render.pages > 1).then(|| Self::page_controls(view, cx));
        if self.doc_zoom() <= 1. {
            return div()
                .size_full()
                .pt(pdf_pad())
                .px(pdf_pad())
                .pb(pdf_pad_bottom())
                .child(Self::pdf_page_view(
                    &view.render,
                    self.look_pdf_area(),
                    true,
                ))
                .children(controls)
                .into_any_element();
        }
        let page = fit_rect(
            Bounds::new(Point::default(), self.look_pdf_area()),
            view.render.width,
            view.render.height,
        )
        .size;
        let sheet = div()
            .w(page.width)
            .h(page.height)
            .flex_none()
            .rounded(theme::r_4())
            .overflow_hidden()
            .shadow(theme::elev_float())
            .child(img(Arc::clone(&view.render.image)).size_full());
        // Sized explicitly: centered while narrower than the stage, scrolling sideways when wider.
        let width = (page.width + pdf_pad() * 2.).max(self.look_area().width);
        let scroller = div()
            .id("ql-pdf-scroll")
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.previewer.look_scroll)
            .child(
                div()
                    .w(width)
                    .flex()
                    .justify_center()
                    .pt(pdf_pad())
                    .px(pdf_pad())
                    .pb(pdf_pad_bottom())
                    .child(sheet),
            )
            .into_any_element();
        div()
            .relative()
            .size_full()
            .child(Self::with_preview_scrollbar(
                scroller,
                &self.previewer.look_scroll,
                &self.previewer.look_scrollbar,
            ))
            .children(controls)
            .into_any_element()
    }

    /// Floating page control over a multi-page PDF: previous, "Page 2 of 14", next.
    pub(super) fn page_controls(view: &PdfView, cx: &mut Context<Self>) -> AnyElement {
        let page = view.pending.map_or(view.page, |(page, _)| page);
        let pages = view.render.pages;
        Self::page_pill(
            t!(
                "preview.page_of",
                page = iris_core::format::format_count(page as usize + 1),
                pages = iris_core::format::format_count(pages as usize)
            )
            .into_owned(),
            (page > 0, page + 1 < pages),
            [
                ("ql-prev-page", t!("preview.prev_page").into_owned()),
                ("ql-next-page", t!("preview.next_page").into_owned()),
            ],
            cx,
        )
    }

    /// Floating previous / `label` / next pill at the bottom of the stage; the buttons turn pages
    /// like ← and →. `can` enables previous and next, `buttons` gives their ids and tooltips.
    pub(in crate::explorer) fn page_pill(
        label: String,
        can: (bool, bool),
        buttons: [(&'static str, String); 2],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let [(prev_id, prev_tip), (next_id, next_tip)] = buttons;
        let office = matches!(prev_id, "ql-prev-office" | "ql-prev-slide");
        floating(
            div()
                .id("ql-pages")
                .child(super::super::ghost_button(
                    prev_id,
                    crate::assets::Icon::ArrowLeft,
                    can.0,
                    prev_tip,
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.turn_pdf_page(PageTurn::Prev, cx);
                    }),
                ))
                .child(
                    div()
                        .min_w(crate::theme::scaled_px(if office { 48. } else { 96. }))
                        .px(theme::s_4())
                        .flex()
                        .justify_center()
                        .child(label),
                )
                .child(super::super::ghost_button(
                    next_id,
                    crate::assets::Icon::ArrowRight,
                    can.1,
                    next_tip,
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.turn_pdf_page(PageTurn::Next, cx);
                    }),
                )),
            office,
        )
    }

    /// Image zoom chip: "Fit · 38%" or the zoom level; a click switches between fit and actual
    /// size, like a click on the image.
    pub(super) fn zoom_chip(
        &self,
        width: u32,
        height: u32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::workspace::TooltipBelowExt as _;
        let actual = actual_size(width, height, scale);
        let label = if self.previewer.zoom.on {
            format!("{:.0}%", self.previewer.zoom.scale * 100.)
        } else {
            let shown = shown_rect(
                Bounds::new(Point::default(), self.look_area()),
                width,
                height,
                scale,
            );
            let percent = shown.size.width / actual.width * 100.;
            if percent >= 99.5 {
                "100%".to_owned()
            } else {
                format!("{} · {percent:.0}%", t!("preview.zoom_fit"))
            }
        };
        let tip = SharedString::from(t!("preview.zoom_tip").into_owned());
        floating(
            div().id("ql-zoom-pill").child(
                div()
                    .id("ql-zoom")
                    .a11y_button(tip.clone())
                    .h(theme::h_ctl())
                    .px(theme::s_12())
                    .flex()
                    .items_center()
                    .rounded(theme::R_FULL)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::wash_strong()).text_color(theme::text()))
                    .tooltip_below(tip)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        let view = this.previewer.zoom.view.get();
                        this.toggle_zoom(view.center(), window.scale_factor(), cx);
                    }))
                    .child(label),
            ),
            true,
        )
    }

    pub(super) fn look_file_icon(
        &self,
        preview: &Preview,
        side: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scale = self.props.screen.1;
        let image = MediaStore::existing(cx).and_then(|media| {
            let keys = MediaKey::windows_entry(
                &preview.entry,
                || preview.path.clone(),
                f32::from(side),
                scale,
            );
            if self.props.look_open {
                let id = cx.entity_id();
                media.update(cx, |media, cx| {
                    media.window_icons(id, &[keys], cx).pop().flatten()
                })
            } else {
                media.read(cx).window_icon(&keys)
            }
        });
        file_visual(&preview.entry, &preview.path, image, side)
    }

    /// Quick Look title bar: file icon, name over a details line (type, size, modified...), then
    /// Open, Open with, Show in folder (search results) and Close. A name too long for the bar
    /// shows whole on hover.
    #[expect(
        clippy::too_many_lines,
        reason = "renders the Quick Look header bar with actions and tooltips"
    )]
    fn quick_look_header(&self, preview: &Preview, cx: &mut Context<Self>) -> impl IntoElement {
        // The title bar is a horizontal bar: its tooltips go below what they explain.
        use crate::workspace::TooltipBelowExt as _;
        let name = SharedString::from(iris_core::tree::leaf(&preview.entry.name).to_owned());
        let is_dir = preview.entry.is_dir_like();
        div()
            .id("ql-title-bar")
            .debug_selector(|| "ql-title-bar".into())
            .h(theme::h_bar())
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_12())
            .pl(theme::s_16())
            .pr(theme::s_8())
            .child(self.look_file_icon(preview, theme::icon_lg(), cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("ql-name")
                            .truncate()
                            .font_weight(theme::FW_STRONG)
                            .tooltip_below(name.clone())
                            .child(name),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::fs_12())
                            .text_color(theme::text_subtle_raised())
                            .child(self.look_meta(preview)),
                    ),
            )
            .when(
                self.props.office_preview
                    && self.props.look_open
                    && !self.props.look_dialog_open
                    && self.office_navigation.is_loading(&preview.path, cx),
                |bar| {
                    bar.child(super::pane::office_loading_badge(
                        "ql-office-loading",
                        false,
                    ))
                },
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme::s_4())
                    .when(!self.props.recycled, |d| d.child(open_button(
                        "ql-open",
                        false,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.look_open(cx)),
                    )))
                    .when(!is_dir && !self.props.recycled, |d| {
                        d.child(super::super::view::buttons::ghost_button_keyed(
                            "ql-open-with",
                            crate::assets::Icon::OpenWith,
                            true,
                            format!("{} (Ctrl+Shift+Enter)", t!("menu.choose_app")),
                            "Ctrl+Shift+Enter",
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                if let Some(path) = this.preview.as_ref().map(|p| p.path.clone()) {
                                    cx.emit(PreviewEvent::OpenWith(path));
                                }
                                cx.stop_propagation();
                            }),
                        ))
                    })
                    // In the folder itself the item is already selected behind the card; in search
                    // results, go to it.
                    .when(self.props.search_mode && !self.props.recycled, |d| {
                        d.child(super::super::ghost_button(
                            "ql-reveal",
                            crate::assets::Icon::Folder,
                            true,
                            t!("menu.open_file_location"),
                            cx.listener(|this, _: &ClickEvent, _, _| {
                                if let Some(path) = this.preview.as_ref().map(|p| p.path.clone()) {
                                    let _ = this.events_tx.send(AppEvent::RevealPath(path));
                                }
                            }),
                        ))
                    })
                    .child(
                        div()
                            .w(px(1.))
                            .h(theme::s_16())
                            .mx(theme::s_4())
                            .bg(theme::line()),
                    )
                    .child(super::super::view::buttons::ghost_button_keyed(
                        "quick-look-close",
                        crate::assets::Icon::Close,
                        true,
                        format!("{} (Esc)", t!("toast.close")),
                        "Esc",
                        cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(PreviewEvent::CloseLook)),
                    )),
            )
    }

    /// The details line under the name: kind, size and what matters for this kind (dimensions,
    /// pages, item count, encoding), then the modified date.
    pub(super) fn look_meta(&self, preview: &Preview) -> String {
        let entry = &preview.entry;
        let mut parts = vec![type_label(entry)];
        match &preview.body {
            PreviewBody::Folder { total, .. } => {
                parts.push(tn!("info.items", *total).into_owned());
            }
            PreviewBody::Archive(listing) => parts.push(archive_summary(listing)),
            _ if entry.is_dir_like() => {}
            body => {
                parts.push(format_size(entry.size));
                // A video's frame size and length (#574), once read.
                if let Some(media) = self.media_shown() {
                    if let Some((width, height)) = media.resolution() {
                        parts.push(format!("{width} × {height}"));
                    }
                    // A playing video shows its time and length in its controls instead.
                    if let Some(ms) = media.duration_ms
                        && !self.look_player_ready(preview)
                    {
                        parts.push(iris_core::media_info::format_duration(ms));
                    }
                }
                match body {
                    PreviewBody::Image {
                        width,
                        height,
                        source_pixels: true,
                        ..
                    } => {
                        parts.push(format!("{width} × {height}"));
                    }
                    PreviewBody::Pdf(view) => {
                        parts.push(tn!("preview.pages_n", view.render.pages as usize).into_owned());
                    }
                    PreviewBody::Slides(view) => {
                        parts.push(tn!("preview.slides_n", view.deck.count).into_owned());
                    }
                    PreviewBody::Workbook(view) => {
                        parts.push(tn!("preview.sheets_n", view.book.names.len()).into_owned());
                    }
                    PreviewBody::Text { encoding, .. } => parts.push(match encoding {
                        TextEncoding::Legacy => t!("preview.encoding_legacy").into_owned(),
                        other => other.label().to_owned(),
                    }),
                    _ => {}
                }
            }
        }
        if let Some(time) = entry.modified {
            parts.push(self.services.shell.format_time(time));
        }
        parts.join(" · ")
    }

    /// The file position and navigation sit below the list.
    fn quick_look_position(&self, bottom: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::components::{IconButton, IconButtonSize};
        use crate::workspace::TooltipBelowExt as _;

        let (index, total) = self.props.position;
        let step =
            |id: &'static str, forward, enabled: bool, tip: String, cx: &mut Context<Self>| {
                let turn = std::f32::consts::FRAC_PI_2;
                IconButton::new(id, crate::assets::Icon::ChevronRight, tip.clone())
                    .size(IconButtonSize::Compact)
                    .turn(if forward { turn } else { -turn })
                    .disabled(!enabled)
                    .selector(id)
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(PreviewEvent::Step { forward });
                    }))
                    .into_div()
                    .tooltip_below(tip)
            };
        div()
            .id("ql-position")
            .debug_selector(|| "ql-position".into())
            .absolute()
            .right(theme::s_8())
            .bottom(bottom)
            .h(look_position_height())
            .px(theme::s_2())
            .flex()
            .items_center()
            .gap(theme::s_2())
            .rounded(theme::R_FULL)
            .bg(theme::overlay())
            .shadow(theme::elev_float())
            .text_size(theme::fs_12())
            .text_color(theme::text_muted())
            .occlude()
            .child(step(
                "ql-prev-item",
                false,
                index.is_some_and(|i| i > 0),
                format!("{} (↑)", t!("preview.prev_item")),
                cx,
            ))
            .child(step(
                "ql-next-item",
                true,
                index.is_some_and(|i| i + 1 < total),
                format!("{} (↓)", t!("preview.next_item")),
                cx,
            ))
            .child(
                div().px(theme::s_6()).child(
                    t!(
                        "preview.position",
                        index = iris_core::format::format_count(index.map_or(0, |i| i + 1)),
                        total = iris_core::format::format_count(total)
                    )
                    .into_owned(),
                ),
            )
    }

    /// Ctrl+Shift+Enter while Quick Look is open on a file: the app chooser, as its Open with
    /// button gives (#795). Anywhere else the key passes on.
    pub(in crate::explorer) fn look_open_with_key(&mut self, cx: &mut Context<Self>) {
        let path = self
            .preview
            .as_ref()
            .filter(|p| self.props.look_open && !p.entry.is_dir_like())
            .map(|p| p.path.clone());
        match path {
            Some(path) => cx.emit(PreviewEvent::OpenWith(path)),
            None => cx.propagate(),
        }
    }

    /// Quick Look's Open: enter a folder, or open a file with its default app; either way Quick
    /// Look closes.
    pub(in crate::explorer) fn look_open(&mut self, cx: &mut Context<Self>) {
        let Some((path, is_dir)) = self
            .preview
            .as_ref()
            .map(|p| (p.path.clone(), p.entry.is_dir_like()))
        else {
            return;
        };
        cx.emit(PreviewEvent::Open {
            path,
            is_dir,
            close_look: true,
        });
    }

    fn capture_pinch(pinched: gpui::Entity<Self>, bounds: Bounds<Pixels>, window: &mut Window) {
        window.on_mouse_event(move |e: &gpui::PinchEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || !bounds.contains(&e.position) {
                return;
            }
            let scale = window.scale_factor();
            let used = pinched.update(cx, |this, cx| {
                if !this.props.look_open
                    || (this.neighbors_visible
                        && this
                            .neighbor_bounds
                            .get()
                            .is_some_and(|b| b.contains(&e.position)))
                {
                    return false;
                }
                this.look_zoom_wheel(e.position, pinch_notches(e.delta), scale, cx);
                true
            });
            if used {
                cx.stop_propagation();
            }
        });
    }

    /// Invisible layer over Quick Look's stage taking Ctrl+wheel (zoom) and, on PDFs and slides,
    /// the wheel at a page's end (page turns) before the content scrolls (capture phase).
    pub(super) fn look_wheel_capture(cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity();
        canvas(
            |bounds, _, _| bounds,
            move |_, bounds, window, _| {
                let movement = this.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let view = movement.read(cx);
                    if !view.props.look_open {
                        return;
                    }
                    let over = view.neighbor_bounds.get().is_some_and(|b| b.contains(&e.position));
                    let selection_changed = e.pressed_button == Some(MouseButton::Left)
                        && view.text_selection.drag(e.position);
                    if over != view.neighbors_hovered || selection_changed {
                        movement.update(cx, |view, cx| {
                            view.update_neighbor_hover(over, cx);
                            if selection_changed { cx.notify(); }
                        });
                    }
                });
                let down = this.clone();
                window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        down.update(cx, |this, _| {
                            if this.neighbors_visible
                                && this.neighbor_bounds.get().is_some_and(|b| b.contains(&e.position))
                            {
                                this.neighbor_scroll_motion = None;
                            }
                        });
                        if e.button == MouseButton::Left && !e.modifiers.control && bounds.contains(&e.position) {
                            down.update(cx, |this, cx| {
                                let in_neighbors = this.neighbors_visible && this.neighbor_bounds.get().is_some_and(|b| b.contains(&e.position));
                                if this.props.look_open && !in_neighbors && this.text_selection.press(e.position, e.modifiers.shift) {
                                    cx.notify();
                                }
                            });
                        }
                    }
                });
                let up = this.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        up.read(cx).text_selection.release();
                    }
                    if phase == DispatchPhase::Capture && up.read(cx).neighbor_drag.is_dragging() {
                        let up = up.downgrade();
                        cx.defer(move |cx| {
                            let _ = up.update(cx, Self::schedule_neighbors_hide);
                        });
                    }
                });
                Self::capture_pinch(this.clone(), bounds, window);
                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !bounds.contains(&e.position) {
                        return;
                    }
                    let in_drawer = this.update(cx, |this, cx| {
                        if this.neighbors_visible
                            && this.neighbor_bounds.get().is_some_and(|b| b.contains(&e.position))
                        {
                            this.neighbor_scroll_motion = None;
                            this.schedule_neighbors_hide(cx);
                            true
                        } else {
                            false
                        }
                    });
                    if in_drawer {
                        return;
                    }
                    let line = crate::theme::scaled_px(20.);
                    // Set to a screen at a time, a notch is one all the same (three lines here).
                    let delta = e.delta.pixel_delta_by_page(line, line * 3.);
                    let scale = window.scale_factor();
                    let used = this.update(cx, |this, cx| {
                        if !this.props.look_open {
                            return false;
                        }
                        if e.modifiers.control {
                            this.look_zoom_wheel(e.position, wheel_notches(delta.y, line), scale, cx);
                            return true;
                        }
                        this.look_wheel_pages(delta, cx)
                    });
                    if used {
                        cx.stop_propagation();
                    }
                });
            },
        )
        // Pinned to the corner: without insets an absolute box sits where it would flow, below
        // the stage's content.
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }

    /// Quick Look body: images fill the stage and zoom with the wheel, toggle actual size on click
    /// and pan by drag; PDF pages sit on the stage with a page control; text reads like an editor;
    /// items without a preview get a large icon and an Open button.
    #[expect(
        clippy::too_many_lines,
        reason = "The image's mouse handling is one chain; the other kinds return early above it"
    )]
    pub(super) fn quick_look_body(
        &self,
        preview: &Preview,
        buttons_right: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The next item still loading, briefly: the picture before it stays (#1184), rather than
        // an empty stage between the two. Past the grace the placeholder shows as before.
        if let PreviewBody::Loading(since) = preview.body
            && since.elapsed() < super::LOADING_GRACE
            && let Some(leaving) = &self.previewer.leaving
        {
            return self.quick_look_body(leaving, buttons_right, window, cx);
        }
        // A video Quick Look plays covers its poster frame once its first frame is in.
        if let Some(player) = self.video_player(preview, buttons_right, cx) {
            return player;
        }
        let open = |cx: &Context<Self>| {
            open_button(
                "ql-empty-open",
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| this.look_open(cx)),
            )
            .into_any_element()
        };
        let zoom = self.doc_zoom();
        let (width, height, image) = match &preview.body {
            PreviewBody::Image {
                image,
                width,
                height,
                ..
            } => (*width, *height, image),
            PreviewBody::Pdf(view) => return self.pdf_look(view, cx),
            PreviewBody::Text { doc, .. } => {
                let wrap = !Self::is_table_text(preview);
                return Self::with_preview_scrollbars(
                    super::text::code_view(
                        doc,
                        Some(zoom),
                        wrap,
                        &self.previewer.look_scroll,
                        Some(&self.text_selection),
                    ),
                    &self.previewer.look_scroll,
                    &self.previewer.look_scrollbar,
                    (!wrap).then_some(&self.previewer.look_hscrollbar),
                );
            }
            PreviewBody::Markdown(text) => {
                if let Some(page) = text.virtual_view(true, zoom, Some(&self.text_selection)) {
                    return page;
                }
                let page = div()
                    .id("preview-markdown")
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .overflow_y_scroll()
                    .track_scroll(&self.previewer.look_scroll)
                    .p(theme::s_24())
                    .child(
                        div()
                            .w_full()
                            // Zoomed text keeps as many words per line, up to the stage's width.
                            .max_w(theme::read_w() * zoom)
                            .px(theme::s_32())
                            .py(theme::s_24())
                            .map(theme::preview_sheet)
                            .rounded(theme::r_12())
                            .child(super::super::markdown_view::markdown_at(text, true, zoom, Some(&self.text_selection))),
                    )
                    .into_any_element();
                return Self::with_preview_scrollbar(
                    page,
                    &self.previewer.look_scroll,
                    &self.previewer.look_scrollbar,
                );
            }
            PreviewBody::Gzip(inner) => {
                let detail = format!(
                    "{} · {} · {}",
                    type_label(&preview.entry),
                    format_size(preview.entry.size),
                    gzip_summary(inner)
                );
                return look_empty(
                    self.look_file_icon(preview, theme::icon_hero(), cx),
                    Some(detail.into()),
                    open(cx),
                );
            }
            PreviewBody::Nothing => {
                let mut detail = type_label(&preview.entry);
                if !preview.entry.is_dir_like() {
                    detail = format!("{detail} · {}", format_size(preview.entry.size));
                }
                return look_empty(
                    self.look_file_icon(preview, theme::icon_hero(), cx),
                    Some(detail.into()),
                    open(cx),
                );
            }
            PreviewBody::Cloud => {
                return look_empty(
                    gpui::svg()
                        .path(crate::assets::Icon::Cloud.path())
                        .size(theme::icon_hero() / 2.)
                        .text_color(theme::text_subtle())
                        .into_any_element(),
                    Some(t!("preview.cloud").into_owned().into()),
                    open(cx),
                );
            }
            PreviewBody::Unreadable(reason) => {
                return look_empty(
                    self.look_file_icon(preview, theme::icon_hero(), cx),
                    Some(reason.clone()),
                    open(cx),
                );
            }
            PreviewBody::Document(doc) => {
                return Self::with_preview_scrollbar(
                    super::office::document_at(
                        doc,
                        Some(zoom),
                        &self.previewer.look_scroll,
                        Some(&self.text_selection),
                    ),
                    &self.previewer.look_scroll,
                    &self.previewer.look_scrollbar,
                );
            }
            PreviewBody::Workbook(view) => {
                return div()
                    .size_full()
                    .p(theme::s_8())
                    .child(self.workbook_look(view, cx))
                    .into_any_element();
            }
            PreviewBody::Slides(view) => return self.slides_look(view, cx),
            // Pictures, video frames, PDFs and slides wait on the stage with the same pulsing
            // frame as the side pane: bars would flash where the picture lands.
            PreviewBody::Loading(since) if media_loading(&preview.path, &preview.entry) => {
                return div()
                    .size_full()
                    .p(theme::s_8())
                    .child(media_placeholder(*since, &preview.path, &preview.entry))
                    .into_any_element();
            }
            PreviewBody::Loading(_) | PreviewBody::Folder { .. } | PreviewBody::Archive(_) => {
                let body = match &preview.body {
                    PreviewBody::Archive(listing) => {
                        Self::archive_list_at(listing, Some(zoom), &self.previewer.look_scroll)
                    }
                    PreviewBody::Folder { entries, total } => Self::folder_list_at(
                        &preview.path,
                        entries,
                        *total,
                        Some(zoom),
                        &self.previewer.look_scroll,
                        None,
                    ),
                    _ => Self::preview_body(
                        preview,
                        &self.previewer.look_scroll,
                        (
                            Rc::clone(&self.previewer.look_scrollbar),
                            Rc::clone(&self.previewer.look_hscrollbar),
                        ),
                        self.look_area(),
                        window.scale_factor(),
                    ),
                };
                let body = if Self::scrolls(&preview.body) {
                    Self::with_preview_scrollbar(
                        body,
                        &self.previewer.look_scroll,
                        &self.previewer.look_scrollbar,
                    )
                } else {
                    body
                };
                return div()
                    .size_full()
                    .p(theme::s_8())
                    .child(body)
                    .into_any_element();
            }
        };
        let view = Rc::clone(&self.previewer.zoom.view);
        let capture = canvas(move |bounds, _, _| view.set(bounds), |_, (), _, _| {})
            .absolute()
            .size_full();
        let picture = if self.previewer.zoom.on {
            let content = self.zoomed_size(width, height, window.scale_factor());
            let source = self
                .previewer
                .zoom
                .full
                .clone()
                .unwrap_or_else(|| Arc::clone(image));
            img(source)
                .absolute()
                .left(self.previewer.zoom.pan.x)
                .top(self.previewer.zoom.pan.y)
                .w(content.width)
                .h(content.height)
                .into_any_element()
        } else {
            // Compute the fit rect ourselves; GPUI's img sizes by the image ratio and crops
            // portrait photos.
            let area = Bounds::new(Point::default(), self.look_area());
            let fit = shown_rect(area, width, height, window.scale_factor());
            img(Arc::clone(image))
                .absolute()
                .left(fit.origin.x)
                .top(fit.origin.y)
                .w(fit.size.width)
                .h(fit.size.height)
                .into_any_element()
        };
        let stage = div()
            .id("ql-image")
            .debug_selector(|| "ql-image".into())
            .relative()
            .size_full()
            .overflow_hidden()
            .when(self.previewer.zoom.on, |d| d.cursor(gpui::CursorStyle::OpenHand))
            .when(!self.previewer.zoom.on, |d| d.cursor(gpui::CursorStyle::PointingHand))
            .child(capture)
            .child(picture)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    this.previewer.zoom.press = Some((e.position, e.position));
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, window, cx| {
                let Some((start, last)) = this.previewer.zoom.press else {
                    return;
                };
                if e.pressed_button != Some(MouseButton::Left) {
                    this.previewer.zoom.press = None;
                    return;
                }
                if this.previewer.zoom.on {
                    this.pan_zoom(e.position - last, window.scale_factor(), cx);
                }
                this.previewer.zoom.press = Some((start, e.position));
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, window, cx| {
                    let Some((start, _)) = this.previewer.zoom.press.take() else {
                        return;
                    };
                    let moved = e.position - start;
                    if moved.x.abs() < crate::theme::scaled_px(4.) && moved.y.abs() < crate::theme::scaled_px(4.) {
                        this.toggle_zoom(e.position, window.scale_factor(), cx);
                    }
                    cx.stop_propagation();
                }),
            )
            // Wheel zooms around the pointer (like image viewers). Windows reports a wheel notch as
            // three lines by default, so three lines (or the same distance in touchpad pixels)
            // make one zoom step.
            .on_scroll(cx.listener(|this, e: &ScrollEvent, window, cx| {
                let line = crate::theme::scaled_px(20.);
                let delta = e.delta.pixel_delta_by_page(line, line * 3.);
                let notches = wheel_notches(delta.y, line);
                this.wheel_zoom(e.position, notches, window.scale_factor(), cx);
                cx.stop_propagation();
            }));
        div()
            .relative()
            .size_full()
            .child(stage)
            .child(self.zoom_chip(width, height, window.scale_factor(), cx))
            .into_any_element()
    }
}

impl PreviewPane {
    pub(super) fn look_text_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if !self.props.look_open {
            return false;
        }
        let Some(preview) = &self.preview else {
            return false;
        };
        let document = match &preview.body {
            PreviewBody::Text { doc, .. } => Some(Rc::clone(doc)),
            PreviewBody::Markdown(_)
            | PreviewBody::Document(_)
            | PreviewBody::Slides(_)
            | PreviewBody::Workbook(_) => None,
            _ => return false,
        };
        match key {
            "a" => {
                let last = match &preview.body {
                    PreviewBody::Workbook(view) => view.last_cell(),
                    _ => document.as_ref().and_then(|doc| doc.last_selection_row()),
                };
                self.text_selection.select_all(last);
                cx.notify();
            }
            "c" => {
                if let Some(range) = self.text_selection.range() {
                    if let Some(doc) = document {
                        self.text_copy = doc.copy_range(range, cx);
                    } else {
                        let text = match &preview.body {
                            PreviewBody::Workbook(view) => view.selected_text(&range),
                            _ => self.text_selection.plain_text(&range),
                        };
                        if !text.is_empty() {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                        }
                    }
                }
            }
            // Pasting the copied text works in other apps. The preview does not edit the file.
            "v" | "x" => {}
            _ => return false,
        }
        true
    }
}

fn file_visual(
    entry: &Entry,
    path: &std::path::Path,
    image: Option<Arc<RenderImage>>,
    side: Pixels,
) -> AnyElement {
    if image.is_some() {
        return super::super::view::cells::entry_visual(entry, image, side);
    }
    kind_icon(known_kind(path, entry), side)
}

fn neighbor_row_height() -> Pixels {
    theme::scaled_px(28.)
}

fn neighbor_width(window: &Window) -> Pixels {
    theme::scaled_px(252.).min(look_card(window.viewport_size()).width * 0.4)
}

/// Quick Look card size for a window: most of it, keeping a margin on every side, and no larger
/// than [`theme::ql_max_w()`] × [`theme::ql_max_h()`] on big screens.
pub(crate) fn look_card(viewport: gpui::Size<Pixels>) -> gpui::Size<Pixels> {
    let side = |total: Pixels, max: Pixels| {
        let margin = (total * (1. - LOOK_SHARE) / 2.).max(theme::ql_margin());
        (total - margin * 2.).min(max).max(px(1.))
    };
    gpui::size(
        side(viewport.width, theme::ql_max_w()),
        side(viewport.height, theme::ql_max_h()),
    )
}

fn look_card_surface<E: gpui::Styled>(element: E) -> E {
    theme::frosted_surface(element, theme::scaled_px(16.), theme::elev_3(), true)
}

/// The stage and its children stay inside the shell's border and rounded corners.
pub(super) fn look_stage_size(viewport: gpui::Size<Pixels>) -> gpui::Size<Pixels> {
    let card = look_card(viewport);
    let border = px(2.);
    gpui::size(
        (card.width - border - theme::s_8() * 2.).max(px(1.)),
        (card.height - border - theme::h_bar() - theme::s_4() - theme::s_8()).max(px(1.)),
    )
}

/// What sits behind Quick Look's content: the darker stage for images, PDFs and pages to read (so
/// they read edge to edge, or as a sheet), paper for text and code, the card itself for lists and
/// empty states.
pub(super) fn look_backdrop(preview: &Preview) -> gpui::Rgba {
    match &preview.body {
        // Pages to read sit on the stage too, as a sheet (see the Markdown and document bodies).
        PreviewBody::Image { .. }
        | PreviewBody::Pdf(_)
        | PreviewBody::Slides(_)
        | PreviewBody::Markdown(_)
        | PreviewBody::Document(_) => theme::stage(),
        PreviewBody::Loading(_) if media_loading(&preview.path, &preview.entry) => theme::stage(),
        PreviewBody::Text { .. } => theme::surface(),
        _ => theme::overlay(),
    }
}

/// Kinds Quick Look shows on the darker stage (images, PDF pages, slides).
pub(super) fn on_stage(entry: &Entry) -> bool {
    matches!(file_kind(entry), FileKind::Image | FileKind::Pdf)
        || iris_core::office::office_kind(&entry.name)
            == Some(iris_core::office::OfficeKind::Presentation)
}

/// Media that waits behind a picture-shaped placeholder: what lands on the stage as a picture
/// (images, PDF pages, slides) and a video, which lands as its frame.
pub(super) fn media_loading(path: &std::path::Path, entry: &Entry) -> bool {
    on_stage(entry) || known_kind(path, entry) == FileKind::Video
}

/// A pill floating at the bottom of Quick Look's stage (page control, zoom). It occludes, so
/// clicks on it don't reach the image underneath.
/// `start` places it at the lower left, clear of file navigation.
pub(super) fn floating(pill: gpui::Stateful<gpui::Div>, start: bool) -> AnyElement {
    div()
        .absolute()
        .bottom(theme::s_12())
        .left_0()
        .right_0()
        .px(theme::s_12())
        .flex()
        .when(!start, gpui::Styled::justify_center)
        .child(
            pill.occlude()
                .h(theme::h_ctl() + theme::s_4())
                .p(theme::s_2())
                .flex()
                .items_center()
                .gap(theme::s_2())
                .rounded(theme::R_FULL)
                .bg(theme::overlay())
                .shadow(theme::elev_float())
                .text_size(theme::fs_12())
                .text_color(theme::text_muted()),
        )
        .into_any_element()
}

/// "Open" text button (Quick Look's title bar and its empty states); `primary` fills it with the
/// accent.
pub(super) fn open_button(
    id: &'static str,
    primary: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    use crate::components::{Button, ButtonSize, ButtonVariant};
    let button = Button::new(id, t!("menu.open").into_owned());
    let button = if primary {
        button
            .variant(ButtonVariant::Primary)
            .size(ButtonSize::Regular)
    } else {
        button
    };
    // Enter does the same (`look_open`'s key), which a screen reader is told with the button.
    button
        .into_div()
        .aria_keyshortcuts("Enter")
        .on_click(on_click)
}

/// Quick Look's empty states: the kind icon large, a title, an optional detail line, and an Open
/// button.
pub(super) fn look_empty(
    icon: AnyElement,
    detail: Option<SharedString>,
    open: AnyElement,
) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(theme::s_8())
        .px(theme::s_24())
        .child(div().mb(theme::s_8()).child(icon))
        .child(
            div()
                .text_size(theme::fs_15())
                .font_weight(theme::FW_STRONG)
                .child(t!("preview.no_preview").into_owned()),
        )
        .children(detail.map(|detail| {
            div()
                .max_w(theme::tooltip_max_w())
                .text_center()
                .text_size(theme::fs_12())
                .text_color(theme::text_subtle_raised())
                .child(detail)
        }))
        .child(div().mt(theme::s_12()).child(open))
        .into_any_element()
}

fn look_position_height() -> Pixels {
    theme::h_ctl_xs() + theme::s_4()
}

/// Share of the window Quick Look takes (before the margin and size caps).
pub(super) const LOOK_SHARE: f32 = 0.88;
/// Room around a PDF page on the stage; below it the floating page control sits clear of the page.
pub(super) fn pdf_pad() -> gpui::Pixels {
    theme::s_24()
}
pub(super) fn pdf_pad_bottom() -> gpui::Pixels {
    crate::theme::scaled_px(56.)
}
