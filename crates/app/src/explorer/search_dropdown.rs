//! Preview a bounded slice of the pane's live search without creating a second search.

use std::path::PathBuf;

use gpui::{
    AnyElement, ClickEvent, Context, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Window,
    div, prelude::*,
};

use super::Explorer;
use super::search_draft::DraftHit;
use super::search_parts::Partition;
use crate::{a11y::A11yExt as _, assets::Icon, media::MediaKey, theme};

pub(super) struct SearchPreview {
    hits: std::sync::Arc<Vec<DraftHit>>,
    pending: [bool; 3],
    virtual_page: bool,
    selected: Option<usize>,
    icons: Vec<Option<std::sync::Arc<gpui::RenderImage>>>,
    scroll: gpui::ScrollHandle,
}

#[derive(Default)]
pub(super) struct SearchDropdown {
    selected: Option<PathBuf>,

    scroll: gpui::ScrollHandle,
}

impl Explorer {
    pub(super) fn draft_hit(&self, ix: usize) -> Option<&DraftHit> {
        self.top_row.draft.as_ref()?.hits.get(ix)
    }
    pub(super) fn clear_dropdown(&mut self) {
        self.top_row.dropdown = SearchDropdown::default();
    }

    pub(super) fn dropdown_index(&self) -> Option<usize> {
        let selected = self.top_row.dropdown.selected.as_ref()?;
        self.top_row
            .draft
            .as_ref()?
            .hits
            .iter()
            .position(|hit| hit.path == *selected)
    }

    pub(super) fn move_dropdown(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        if self.quick_look.open && self.quick_look.target.is_some() {
            self.look_step(forward, cx);
            return true;
        }
        let Some(draft) = self
            .top_row
            .draft
            .as_ref()
            .filter(|draft| !draft.query.trim().is_empty())
        else {
            return false;
        };
        let hits = draft.hits.len();
        if hits == 0 {
            return false;
        }
        let locations = self.path_bar.address.location_count();
        let count = hits + locations + 1;
        let selected = self
            .dropdown_index()
            .or_else(|| self.path_bar.address.selected.map(|row| hits + row))
            .unwrap_or(count - 1);
        let next = (selected + if forward { 1 } else { count - 1 }) % count;
        if next < hits {
            self.select_dropdown(next, cx);
        } else {
            self.clear_dropdown();
            self.path_bar.address.selected = Some(next - hits);
            cx.notify();
        }
        true
    }

    pub(super) fn select_dropdown(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.pick_dropdown(ix, cx);
        let first_section = if self
            .top_row
            .draft
            .as_ref()
            .is_some_and(|draft| draft.virtual_page)
        {
            2
        } else {
            0
        };
        if let Some(hit) = self.draft_hit(ix) {
            self.top_row
                .dropdown
                .scroll
                .scroll_to_item(ix + hit.section + 1 - first_section);
        }
    }

    pub(super) fn dropdown_space(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        if (key.key != "space" && key.key_char.as_deref() != Some(" "))
            || key.modifiers.control
            || key.modifiers.shift
            || key.modifiers.alt
            || key.modifiers.platform
            || self.path_bar.input.read(cx).menu_open()
        {
            return;
        }
        let hit = self.dropdown_index().and_then(|ix| {
            self.draft_hit(ix)
                .map(|hit| (ix, hit.path.clone(), hit.entry.clone()))
        });
        if self.quick_look.open {
            self.close_quick_look(cx);
        } else if let Some((ix, path, entry)) = hit {
            self.quick_look.index = Some(ix);
            self.quick_look.target = Some((path, entry));
            self.toggle_quick_look(cx);
        } else {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    pub(super) fn pick_dropdown(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.draft_hit(index) else {
            return;
        };
        let path = hit.path.clone();
        let target = (self.quick_look.open && self.quick_look.target.is_some())
            .then(|| (path.clone(), hit.entry.clone()));
        self.path_bar.address.selected = None;
        self.top_row.dropdown.selected = Some(path);
        if let Some(target) = target {
            self.quick_look.target = Some(target);
            self.sync_preview(cx);
        }
        cx.notify();
    }
    pub(super) fn dropdown_open_location(
        &mut self,
        _: &super::OpenLocation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = self
            .dropdown_index()
            .and_then(|ix| self.draft_hit(ix))
            .and_then(|hit| hit.path.parent().map(ToOwned::to_owned));
        let selection = self.top_row.dropdown.selected.clone();
        self.cancel_search_draft(cx);
        window.focus(&self.list_focus, cx);
        if let Some((parent, name)) = path.zip(
            selection
                .as_ref()
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned()),
        ) {
            self.navigate_selecting(parent, iris_core::NavKind::New, Some(name.into()), cx);
        }
    }

    pub(super) fn confirm_dropdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hit = self
            .dropdown_index()
            .and_then(|ix| self.draft_hit(ix))
            .cloned();
        self.close_quick_look(cx);
        let draft = self.top_row.draft.take();
        if hit.is_none() {
            self.top_row.draft_workers = None;
        }
        self.clear_dropdown();
        if self.path_bar.editing {
            self.stop_edit_path(window, cx);
        }
        self.path_bar_done(window, cx);
        if let Some(hit) = hit {
            if let Some(draft) = draft {
                self.top_row.draft = Some(draft);
                self.cancel_search_draft(cx);
            }
            if hit.entry.is_dir_like() {
                self.open_from_path_bar(hit.path, cx);
            } else {
                self.open_file(hit.path, cx);
            }
        } else if let Some(draft) = draft {
            let virtual_page = draft.virtual_page && !draft.query.trim().is_empty();
            self.submit_search_draft(draft, cx);
            if virtual_page {
                cx.emit(super::ExplorerEvent::AddressSearchFromPage);
            }
        }
        cx.notify();
    }
    pub(super) fn search_preview(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<SearchPreview> {
        let draft = self
            .top_row
            .draft
            .as_ref()
            .filter(|d| !d.query.trim().is_empty())?;
        Some(SearchPreview {
            icons: self.dropdown_icons(&draft.hits, window, cx),
            hits: std::sync::Arc::clone(&draft.hits),
            pending: if self.search.hint_delay.is_some() {
                [false; 3]
            } else {
                draft.pending
            },
            virtual_page: draft.virtual_page,
            selected: self.dropdown_index(),
            scroll: self.top_row.dropdown.scroll.clone(),
        })
    }

    pub(super) fn render_dropdown(
        draft: &SearchPreview,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let len = draft.hits.len();
        let width = width.min(window.viewport_size().width - theme::s_16());
        let parts = if !crate::global_search::GlobalSearch::allowed(cx) {
            if draft.virtual_page {
                return div()
                    .w(width)
                    .p(theme::s_12())
                    .occlude()
                    .bg(theme::surface())
                    .rounded(theme::r_8())
                    .text_color(theme::text_muted())
                    .child(rust_i18n::t!("search.folder_required").into_owned())
                    .into_any_element();
            }
            &Partition::ALL[..2]
        } else if draft.virtual_page {
            &Partition::ALL[2..]
        } else {
            &Partition::ALL[..]
        };
        let mut rows = Vec::with_capacity(len + parts.len());
        for &part in parts {
            let section = part.index();
            let id = [
                "search-draft-here",
                "search-draft-below",
                "search-draft-computer",
            ][section];
            rows.push(
                div()
                    .id(id)
                    .debug_selector(move || id.to_owned())
                    .a11y(gpui::Role::Heading, part.label())
                    .h(theme::h_ctl_sm())
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(theme::s_6())
                    .px(theme::s_8())
                    .text_size(theme::fs_12())
                    .text_color(theme::text_muted())
                    .child(part.label().into_owned())
                    .when(draft.pending[section], |d| {
                        d.child(rust_i18n::t!("list.searching").into_owned())
                    })
                    .into_any_element(),
            );
            rows.extend(
                (0..len)
                    .filter(|&ix| draft.hits[ix].section == section)
                    .map(|ix| {
                        Self::dropdown_row(
                            &draft.hits[ix],
                            ix,
                            draft.selected == Some(ix),
                            draft.icons.get(ix).cloned().flatten(),
                            cx,
                        )
                    }),
            );
        }
        div()
            .id("search-matches")
            .debug_selector(|| "search-matches".to_owned())
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                if this.top_row.dropdown.selected.is_some() {
                    this.clear_dropdown();
                    cx.notify();
                }
            }))
            .a11y(gpui::Role::List, rust_i18n::t!("address.search"))
            .w(width)
            .h(
                (theme::scaled_px(42.) * f32::from(u16::try_from(len).unwrap_or_default())
                    + theme::h_ctl_sm()
                        * f32::from(u16::try_from(parts.len()).unwrap_or_default())
                    + theme::s_8())
                .min(theme::scaled_px(315.))
                .min(window.viewport_size().height * 0.62),
            )
            .flex()
            .rounded(theme::r_12())
            .occlude()
            .child(
                div()
                    .id("search-match-rows")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .p(theme::s_4())
                    .overflow_y_scroll()
                    .track_scroll(&draft.scroll)
                    .children(rows),
            )
            .into_any_element()
    }

    fn dropdown_icons(
        &self,
        hits: &[DraftHit],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<Option<std::sync::Arc<gpui::RenderImage>>> {
        let size = f32::from(theme::icon());
        let scale = window.scale_factor();
        let keys: Vec<_> = hits
            .iter()
            .map(|hit| MediaKey::windows_entry(&hit.entry, || hit.path.clone(), size, scale))
            .collect();
        let owner = cx.entity_id();
        self.media
            .update(cx, |media, cx| media.window_icons(owner, &keys, cx))
    }

    fn dropdown_row(
        hit: &DraftHit,
        ix: usize,
        picked: bool,
        image: Option<std::sync::Arc<gpui::RenderImage>>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let path = &hit.path;
        let folder = hit.entry.is_dir_like();
        let title = path.file_name().map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        let subtitle = path.display().to_string();
        div()
            .id(("search-match", ix))
            .debug_selector(move || format!("search-match-{ix}"))
            .a11y(gpui::Role::ListItem, title.clone())
            .aria_selected(picked)
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::s_8())
            .px(theme::s_8())
            .h(theme::scaled_px(42.))
            .rounded(theme::r_8())
            .cursor_pointer()
            .relative()
            .child(crate::motion::selection_mark(
                picked,
                div().rounded(theme::r_4()).bg(theme::signal_wash()),
            ))
            .hover(|d| d.bg(theme::wash()))
            .child(image.map_or_else(
                || {
                    crate::assets::tinted(
                        if folder { Icon::Folder } else { Icon::FileExt },
                        theme::icon(),
                        theme::text_muted(),
                    )
                },
                |image| crate::media::icon_element(image, theme::icon()),
            ))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().truncate().child(title))
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::fs_11())
                            .text_color(theme::text_subtle())
                            .child(subtitle),
                    ),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.pick_dropdown(ix, cx);
                if event.click_count() > 1 {
                    this.confirm_dropdown(window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if let Some(hit) = this.draft_hit(ix).cloned() {
                        this.cancel_search_draft(cx);
                        if this.path_bar.editing {
                            this.stop_edit_path(window, cx);
                        }
                        this.open_draft_context_menu(hit, event.position, window, cx);
                    }
                    cx.stop_propagation();
                }),
            )
            .into_any_element()
    }
}
