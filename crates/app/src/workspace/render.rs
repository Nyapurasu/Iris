//! Drawing the window: the frame with the sidebar column, the page or the panes, the overlays over
//! them, and the tabs on top.

use gpui::{
    AnyElement, App, ClickEvent, Context, MouseButton, MouseDownEvent, MouseUpEvent, Window, div,
    prelude::*, px,
};
use rust_i18n::t;

use super::tab_lifecycle::TabSlot;
use super::tooltips::note_menu_open;
use super::{
    CompareFolders, DuplicateTab, OpenPalette, OpenSetupGuide, OpenTerminal, OpenWorkspaces,
    SelectDifferences, ToggleSyncBrowsing, Workspace, drag_area, tabmove, tabstrip, update_page,
    welcome,
};
use crate::a11y::A11yExt as _;
use crate::theme::{self, UiFont as _};

impl Render for Workspace {
    #[expect(
        clippy::too_many_lines,
        reason = "the window's element tree reads top to bottom"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::redraw::drawing(cx.entity_id());
        if let Some(media) = crate::media::MediaStore::existing(cx) {
            let owner = cx.entity_id();
            media.update(cx, |media, cx| {
                media.drawing(window.window_handle().window_id(), owner, cx);
            });
        }
        crate::frame_probe::frame_started();
        crate::a11y::sync(window);
        {
            let sidebar = self.sidebar.read(cx);
            sidebar.keys.focused.set(sidebar.focus.is_focused(window));
        }
        // Only the first frame times the start.
        let start_clock = std::mem::take(&mut self.start_clock);
        self.last_viewport_width = window.viewport_size().width;
        #[cfg(feature = "plugins")]
        self.sync_plugin_views(cx);
        self.sync_window_title(window, cx);
        self.publish_api_state(window, cx);
        #[cfg(feature = "plugins")]
        let plugin_dialog =
            crate::plugins::ui::dialog(window, cx).map(IntoElement::into_any_element);
        #[cfg(not(feature = "plugins"))]
        let plugin_dialog: Option<AnyElement> = None;
        #[cfg(feature = "plugins")]
        let plugin_notice = crate::plugins::notifications::render(window, cx);
        #[cfg(not(feature = "plugins"))]
        let plugin_notice: Option<AnyElement> = None;
        self.drop_stale_menu();
        note_menu_open(window, self.menu.is_some());
        let sidebar_menu = self.render_sidebar_menu(window, cx);
        // The settings dropdown's list shown last frame draws again after this one: with the rows
        // the page draws now, or not at all once its dropdown (or the page) closed, and its window
        // goes.
        if let Some(popup) = self.dropdown_window.take() {
            App::defer(cx, move |cx| {
                let _ = popup.update(cx, |_, window, _| window.refresh());
            });
        }
        self.after_drag(window, cx);
        self.tab_drag.frame();
        if !cx.has_active_drag()
            && let Some(editor) = &mut self.layout_editor
        {
            editor.cancel_drag();
        }
        self.sidebar.update(cx, |s, cx| {
            s.favorite_drag.frame();
            s.pin_target.update(window, cx);
        });
        self.sync_locks(cx);
        let convert_dialog = self
            .video_conversion
            .as_ref()
            .is_some_and(|panel| panel.read(cx).has_dialog());
        let archive_dialog = self.archive_dialog(cx).or_else(|| {
            if plugin_dialog.is_some()
                || self.dialogs.net().is_some()
                || self.dialogs.archive_password().is_some()
                || self.palette.open.is_some()
                || self.layout_editor.is_some()
                || self.settings_open()
                || convert_dialog
                || self.menu.is_some()
            {
                return None;
            }
            self.archive_edit_dialog(window, cx)
        });
        let gesture_overlay = archive_dialog.is_some()
            || plugin_dialog.is_some()
            || self.menu.is_some()
            || self.dialogs.net().is_some()
            || self.dialogs.archive_password().is_some()
            || self.palette.open.is_some()
            || self.layout_editor.is_some()
            || self.settings_open()
            || convert_dialog;
        let tab_preview = if gesture_overlay || cx.has_active_drag() {
            self.hide_tab_preview(cx);
            None
        } else {
            self.render_tab_preview(window, cx)
        };
        self.tab_layout.borrow_mut().clear();
        self.sync_panes(gesture_overlay, window, cx);
        self.recycle_follow_navigation(cx);
        self.sync_home_page(window, cx);
        self.sync_history_pages(cx);
        self.whats_new_follow_navigation(cx);
        Self::whats_new_on_startup(window, cx);
        self.save_session_if_changed(window, cx);
        self.refresh_compare(cx);
        let horizontal = self.tabs_horizontal(cx);
        let narrow = !horizontal && self.narrow_fused_sidebar();
        if !narrow {
            self.narrow_sidebar_open = false;
        }
        // What the sidebar draws from the window, as of this frame: it redraws only if that
        // changed.
        if let Some(motion) = self.sidebar_width_motion {
            if !crate::motion::enabled()
                || narrow
                || motion.to != self.resting_sidebar_width(cx)
                || motion.progress(cx) >= 1.
            {
                self.sidebar_width_motion = None;
            } else {
                window.request_animation_frame();
            }
        }
        if self.tab_lifecycle.tick(cx)
            && (horizontal
                || !Self::sidebar_collapsed(cx)
                || self.narrow_sidebar_open
                || self.sidebar.read(cx).peek.is_open())
        {
            window.request_animation_frame();
        }
        if let Some(exit) = self.split_exit.as_ref() {
            let active_id = self.tabs[self.active].id;
            let elapsed = cx
                .background_executor()
                .now()
                .saturating_duration_since(exit.started);
            if !crate::motion::enabled()
                || exit.tab_id != active_id
                || self.tabs[self.active].is_split()
                || exit.horizontal != horizontal
                || elapsed >= super::SPLIT_EXIT
            {
                self.split_exit = None;
            } else {
                window.request_animation_frame();
            }
        }
        let mut props = self.sidebar_props(cx);
        if horizontal {
            self.strip.fit_titles(&mut props.tabs.rows, window, cx);
        } else {
            self.strip.clear_titles();
        }
        let peek_full = if horizontal {
            theme::sidebar_full_width()
        } else {
            props.fusion_width
        };
        let peek_width = if props.collapsed && !narrow && !self.settings_overlay_visible() {
            self.sidebar.read(cx).peek_visible_width(peek_full, cx)
        } else {
            None
        };
        if peek_width
            .is_some_and(|width| width < peek_full || !self.sidebar.read(cx).peek.is_open())
        {
            window.request_animation_frame();
        }
        // Mica needs a cutout across the caption as well as the file pane.
        // Acrylic instead samples the tabs underneath the floating panel.
        let rail = theme::rail_w();
        let covered = peek_width
            .filter(|_| !theme::acrylic())
            .or_else(|| {
                props
                    .dock_visual
                    .map(|(width, floating)| rail + (width - rail) * floating)
            })
            .unwrap_or(rail)
            .max(rail);
        props.peek_width = peek_width;
        self.sidebar.update(cx, |s, cx| s.set_props(props, cx));
        let mut caption = self.render_caption(horizontal, window, cx);
        // The tab strip shares the toggle's fixed origin, independent of the
        // moving sidebar and of any clipping applied to the pane below it.
        let strip = if horizontal { caption.take() } else { None };
        // Left column: title row (window drag area) and sidebar, or the column of icons it
        // collapses to. The sidebar draws itself, as a view of its own.
        let left = div()
            .id("sidebar-column")
            .debug_selector(|| "sidebar-column".to_owned())
            .w(self.visible_sidebar_width(cx))
            .flex_none()
            .h_full()
            .relative()
            .flex()
            .flex_col()
            .children((!narrow).then(|| self.sidebar.clone()));
        // A page replaces the panes; the sidebar stays.
        let virtual_page = if self.layout_editor.is_some() {
            None
        } else {
            self.render_archive_page(window, cx)
                .or_else(|| self.render_recycle_page(window, cx))
                .or_else(|| self.render_home_page(window, cx))
                .or_else(|| self.render_whats_new_page(window, cx))
        };
        #[cfg(feature = "plugins")]
        let virtual_page = virtual_page.or_else(|| {
            self.layout_editor
                .is_none()
                .then(|| self.render_plugin_tab(window, cx))
                .flatten()
        });
        let virtual_page = virtual_page.map(|(toolbar, page)| {
            let (look, bitlocker) = self.active_view().clone().update(cx, |explorer, cx| {
                explorer.prepare_bitlocker(window, cx);
                (
                    explorer.render_page_look(window, cx),
                    explorer.render_bitlocker(window, cx),
                )
            });
            let content = div()
                .relative()
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .children(look)
                .child(page)
                .children(bitlocker)
                .into_any_element();
            (toolbar, content)
        });
        let (caption, page) = match virtual_page {
            Some((toolbar, page)) if horizontal => (
                caption,
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(toolbar)
                        .child(page)
                        .into_any_element(),
                ),
            ),
            Some((toolbar, page)) => (Some(toolbar), Some(page)),
            None => (caption, None),
        };
        let content = page.unwrap_or_else(|| {
            self.hand_start_clock(start_clock, cx);
            self.render_panes(window, cx)
        });
        let content = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(horizontal, |column| {
                column.child(div().h(theme::h_tab_bar()).flex_none())
            })
            .children(caption)
            .child(content)
            .into_any_element();
        let drawer = narrow && self.narrow_sidebar_open;
        // Native material shows through a cutout in the pane. An Acrylic peek instead
        // samples the pane itself, so its covered area needs to stay in the scene.
        let material_clip = if theme::mica() && drawer {
            self.fusion_sidebar_width()
        } else if theme::mica() {
            let docked = self.visible_sidebar_width(cx);
            let visual = peek_width.filter(|_| !theme::acrylic()).or_else(|| {
                self.sidebar_width_motion
                    .map(|motion| motion.visual_width(cx))
            });
            (visual.unwrap_or(docked) - docked).max(px(0.))
        } else {
            px(0.)
        };
        let content = if material_clip > px(0.) {
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .ml(material_clip)
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .left(-material_clip)
                        .flex()
                        .child(content),
                )
                .into_any_element()
        } else {
            content
        };
        let body = div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .when(!narrow, |d| d.child(left))
            .child(content)
            .when(!narrow, |d| d.children(self.render_sidebar_edge(cx)))
            .when_some(strip, |body, strip| {
                // Clip the covered portion without reflowing the tabs.
                body.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(covered)
                        .right_0()
                        .h(theme::h_tab_bar())
                        .overflow_hidden()
                        .occlude()
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left(rail - covered)
                                .right_0()
                                .h_full()
                                .child(strip),
                        ),
                )
            })
            .when(drawer, |d| {
                d.child(
                    div()
                        .id("narrow-sidebar-scrim")
                        .absolute()
                        .top_0()
                        .right_0()
                        .bottom_0()
                        .left(self.fusion_sidebar_width())
                        .occlude()
                        .bg(theme::scrim())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                this.narrow_sidebar_open = false;
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .id("narrow-sidebar")
                        .debug_selector(|| "narrow-sidebar".to_owned())
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .w(self.fusion_sidebar_width())
                        .when(!theme::mica(), |d| d.bg(theme::frame()))
                        .occlude()
                        .shadow(theme::elev_3())
                        .child(self.sidebar.clone()),
                )
            });
        let settings = self.render_settings_dialog(window, cx);
        let root = div()
            .id("workspace")
            .key_context("Workspace")
            .when(self.settings_open() || convert_dialog, |d| {
                d.a11y_node(gpui::accesskit::Node::set_hidden)
            });
        // Where no place under the pointer takes a drop, the drag card and the cursor of a drag
        // from another program say so.
        let workspace = crate::explorer::report_nothing(root, crate::explorer::drop_policy::Target::Nothing)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::frame())
            .text_color(theme::text())
            .ui_font()
            .text_size(theme::fs_14())
            // First, so it hears every mouse event before the elements do.
            .child(self.held_buttons.watch())
            .child(self.touch_hold.watch())
            .capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.hide_tab_preview(cx);
            }))
            .on_mouse_exit(cx.listener(|this, _: &gpui::MouseExitEvent, window, cx| {
                this.hide_tab_preview(cx);
                this.sidebar
                    .update(cx, |s, cx| s.more_locations_pointer_exited(window, cx));
            }))
            .when(
                self.dividers.panes || self.dividers.sidebar,
                gpui::Styled::cursor_col_resize,
            )
            .when(
                self.sidebar.read(cx).places_divider.is_some(),
                gpui::Styled::cursor_row_resize,
            )
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(|this, _: &DuplicateTab, window, cx| {
                this.duplicate_tab(this.active, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenTerminal, _, cx| {
                let view = this.active_view().clone();
                view.update(cx, |e, _| e.open_terminal(&[]));
            }))
            .on_action(cx.listener(Self::new_window))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::focus_next_region))
            .on_action(cx.listener(Self::focus_prev_region))
            .on_action(cx.listener(Self::focus_next_stop))
            .on_action(cx.listener(Self::focus_prev_stop))
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, window, cx| {
                this.peek_pointer_moved(e, cx);
                this.sidebar
                    .update(cx, |s, cx| s.more_locations_pointer_moved(e.position, window, cx));
            }))
            .on_action(cx.listener(Self::open_palette))
            .on_action(cx.listener(Self::open_command_palette))
            .on_action(cx.listener(|this, _: &super::edit_layout::EditLayout, window, cx| {
                this.open_layout_editor(window, cx);
            }))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::close_active))
            .on_action(cx.listener(Self::reopen_closed_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::prev_tab))
            .on_action(cx.listener(|this, _: &ToggleSyncBrowsing, _, cx| {
                this.toggle_sync(this.active, cx);
            }))
            .on_action(cx.listener(|this, _: &CompareFolders, _, cx| {
                this.toggle_compare(this.active, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectDifferences, _, cx| {
                this.select_differences(this.active, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenWorkspaces, window, cx| {
                this.open_workspaces(window, cx);
            }))
            .on_action(|_: &OpenSetupGuide, window, cx| welcome::open_guide(None, window, cx))
            .capture_action(cx.listener(|this, _: &crate::home::HomeUp, _, cx| {
                this.virtual_look_action("up", cx);
            }))
            .capture_action(cx.listener(|this, _: &crate::home::HomeDown, _, cx| {
                this.virtual_look_action("down", cx);
            }))
            .capture_action(cx.listener(|this, _: &crate::recycle_bin::RecycleUp, _, cx| {
                this.virtual_look_action("up", cx);
            }))
            .capture_action(cx.listener(|this, _: &crate::recycle_bin::RecycleDown, _, cx| {
                this.virtual_look_action("down", cx);
            }))
            .capture_action(cx.listener(|this, _: &crate::recycle_bin::RecycleClose, _, cx| {
                this.virtual_look_action("escape", cx);
            }))
            .capture_action(cx.listener(|this, _: &crate::explorer::DeleteFiles, window, cx| {
                this.delete_preview_key(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &crate::recycle_bin::RecyclePurge, window, cx| {
                this.delete_preview_key(window, cx);
            }))
            .capture_key_up(cx.listener(|this, _: &gpui::KeyUpEvent, _, _| {
                this.preview_delete_held = false;
            }))
            .capture_key_down(cx.listener(|this,event: &gpui::KeyDownEvent,window,cx| {
                this.hide_tab_preview(cx);
                if let Some(editor) = &mut this.layout_editor && event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    if cx.has_active_drag() {
                        cx.stop_active_drag(window);
                        editor.cancel_drag();
                        cx.notify();
                    } else {
                        this.finish_layout(false, window, cx);
                    }
                } else {
                    Self::virtual_look_key(this, event, window, cx);
                }
            }))
            .on_key_down(cx.listener(Self::on_key_down))
            .capture_action(cx.listener(|this, _: &crate::explorer::FocusComputerSearch, window, cx| {
                if this.search_computer_from_archive(cx) || this.search_computer_from_recycle(window,cx) {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, a: &crate::explorer::FocusComputerSearch, window, cx| {
                if !this.focus_virtual_search(window, cx) {
                    this.page_key(window, cx, |e, window, cx| e.focus_computer_search(a, window, cx));
                }
            }))
            .capture_action(cx.listener(|this, _: &crate::explorer::FocusSearch, window, cx| {
                if this.focus_archive_search(window, cx) || this.focus_recycle_search(window,cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &crate::explorer::FocusFilter, window, cx| {
                if this.focus_archive_search(window, cx) || this.focus_recycle_search(window,cx) {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, a: &crate::explorer::FocusSearch, window, cx| {
                if !this.focus_virtual_search(window, cx) {
                    this.page_key(window, cx, |e, window, cx| e.focus_search(a, window, cx));
                }
            }))
            .on_action(cx.listener(|this, a: &crate::explorer::FocusFilter, window, cx| {
                // A page with a search box of its own (the Recycle Bin, Home) keeps the key
                // (#559); otherwise the page steps aside for the folder under it (#77).
                if !this.focus_virtual_search(window, cx) {
                    this.page_key(window, cx, |e, window, cx| e.focus_filter(a, window, cx));
                }
            }))
            .on_action(cx.listener(|this, a: &crate::explorer::FocusPathBar, window, cx| {
                // Home has the path bar too (#479): the key edits it there, and Home stays.
                if this.focus_archive_address(window,cx) {
                    return;
                }
                if let Some(home) = this.page_focus(cx) {
                    let view = this.active_view().clone();
                    view.update(cx, |e, cx| e.edit_path_on_home(home, window, cx));
                    return;
                }
                this.page_key(window, cx, |e, window, cx| e.focus_path_bar(a, window, cx));
            }))
            .on_action(cx.listener(|this, a: &crate::explorer::GoUp, window, cx| {
                if !this.archive_up(cx) {
                    this.page_key(window, cx, |e, window, cx| e.go_up(a, window, cx));
                }
            }))
            // Back and forward on a page, as the mouse buttons there: the pane steps through its
            // history, pages included.
            .on_action(cx.listener(|this, a: &crate::explorer::GoBack, window, cx| {
                let view = this.active_view().clone();
                view.update(cx, |e, cx| e.go_back(a, window, cx));
            }))
            .on_action(cx.listener(|this, a: &crate::explorer::GoForward, window, cx| {
                let view = this.active_view().clone();
                view.update(cx, |e, cx| e.go_forward(a, window, cx));
            }))
            .capture_action(cx.listener(|this, _: &crate::explorer::GoBack, window, cx| {
                if this.archive_back(window, cx) {
                    cx.stop_propagation();
                } else if Self::across_tabs(cx) {
                    cx.stop_propagation();
                    this.step_timeline(true, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &crate::explorer::GoForward, window, cx| {
                if this.archive_forward(window,cx) {
                    cx.stop_propagation();
                } else if Self::across_tabs(cx) {
                    cx.stop_propagation();
                    this.step_timeline(false, window, cx);
                }
            }))
            // Mouse back/forward act on release, like File Explorer and browsers (#497).
            .capture_any_mouse_up(cx.listener(|this, event: &MouseUpEvent, window, cx| {
                let MouseButton::Navigate(direction) = event.button else {
                    return;
                };
                if crate::press_guard::is_cancel(event) {
                    return;
                }
                let back = direction == gpui::NavigationDirection::Back;
                if (back && this.archive_back(window, cx)) || (!back && this.archive_forward(window,cx)) {
                    cx.stop_propagation();
                } else if Self::across_tabs(cx) {
                    cx.stop_propagation();
                    this.step_timeline(back, window, cx);
                }
            }))
            // Mouse back/forward anywhere in the window (the sidebar, the tab list, Home and the
            // other pages) move the active tab; over a list the pane itself handles them (#8).
            .on_mouse_up(
                MouseButton::Navigate(gpui::NavigationDirection::Back),
                cx.listener(|this, _: &MouseUpEvent, window, cx| {
                    let view = this.active_view().clone();
                    view.update(cx, |e, cx| e.go_back(&crate::explorer::GoBack, window, cx));
                }),
            )
            .on_mouse_up(
                MouseButton::Navigate(gpui::NavigationDirection::Forward),
                cx.listener(|this, _: &MouseUpEvent, window, cx| {
                    let view = this.active_view().clone();
                    view.update(cx, |e, cx| {
                        e.go_forward(&crate::explorer::GoForward, window, cx);
                    });
                }),
            )
            // Pressing or releasing Ctrl/Shift/Alt during a drag updates the drop action shown on the drag card.
            .on_modifiers_changed(|_, window, cx| {
                if cx.has_active_drag() {
                    window.refresh();
                }
            })
            .child(body)
            .children(tab_preview)
            .children(self.comparison_notice(cx))
            .children(self.render_split_drop_zone(cx))
            // Horizontal tabs: the pin zone floats under the start of the strip, where the pinned
            // tabs are, without moving the tabs.
            .when(horizontal, |d| {
                d.children(self.pin_drop_zone(cx).map(|zone| {
                    // The zone covers the pane below the pinned end of the top tab strip.
                    div()
                        .occlude()
                        .absolute()
                        .top(theme::h_tab_bar() + theme::s_4())
                        .left(self.visible_sidebar_width(cx) + theme::s_8())
                        .w(theme::sidebar_full_width() - theme::s_16())
                        .rounded(theme::r_8())
                        .bg(theme::overlay())
                        .shadow(theme::elev_float())
                        .child(zone)
                }))
            })
            .children(crate::explorer::archive_drop_hint(window,cx,true).map(|hint| {
                let cursor=window.mouse_position();
                gpui::deferred(gpui::anchored().position(cursor+gpui::point(theme::s_12(),theme::s_12()))
                    .snap_to_window_with_margin(theme::s_8())
                    .child(hint.px(theme::s_8()).py(theme::s_4()).bg(theme::overlay()).rounded(theme::r_8()).shadow(theme::elev_float())))
                    .with_priority(4)
            }))
            .children(self.render_drag_out_watch(cx))
            .children(Self::render_drag_end_watch(cx))
            .children(self.render_tab_drop_watch(cx))
            .children(sidebar_menu)
            .children(welcome::welcome_card(window, cx))
            .children(
                self.welcome_closing
                    .as_ref()
                    .filter(|_| !welcome::welcome_due(cx) && crate::motion::enabled())
                    .map(|ghost| {
                        (
                            ghost.value,
                            ghost.id("welcome-leave-veil"),
                            ghost.id("welcome-leave-modal"),
                        )
                    })
                    .map(|(snapshot, veil_id, modal_id)| {
                        welcome::render_closing(snapshot, veil_id, modal_id, window, cx)
                    }),
            )
            .children(update_page::update_notice(cx))
            .children(self.video_conversion.clone().filter(|_| !convert_dialog))
            .children(self.dialogs.net())
            .children(archive_dialog)
            .children(self.dialogs.archive_password())
            .children(plugin_notice)
            .children(plugin_dialog)
            .children(self.saved.panel())
            .children(self.render_layout_editor(window, cx))
            .children(self.palette.open.as_ref().map(|(palette, _)| {
                // Ctrl+T: clicking the backdrop closes it.
                let veil = div()
                    .id("palette-veil")
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .pt(crate::theme::scaled_px(96.))
                    // A light scrim over the whole window (sidebar and title bar too), like
                    // Quick Look; it occludes so the list underneath shows no hover.
                    .occlude()
                    .bg(theme::scrim())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, window, cx| {
                            this.dismiss_palette(window, cx);
                        }),
                    )
                    // Ctrl+T panel slides down and fades in (with the veil).
                    .child(crate::motion::appear(
                        div().child(palette.clone()),
                        "palette-appear",
                        0.,
                        -crate::motion::SLIDE,
                    ));
                crate::motion::appear(veil, "palette-veil-appear", 0., 0.)
            }))
            // Dismissed: the veil and panel fade out together, inert.
            .children(
                self.palette.closing
                    .as_ref()
                    .filter(|_| self.palette.open.is_none() && crate::motion::enabled())
                    .map(|ghost| {
                        gpui::AnimationExt::with_animation(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .flex_col()
                                .items_center()
                                .pt(crate::theme::scaled_px(96.))
                                .bg(theme::scrim())
                                .child(crate::motion::inert(div().child(ghost.value.clone()))),
                            ghost.id("palette-leave"),
                            crate::motion::exit(),
                            |el, t| crate::motion::slide_out(el, t, 0., 0.),
                        )
                    }),
            )
            .children(crate::frame_probe::marker())
            // Last, so it is what a screen reader finds at the window's bottom edge.
            .children(self.render_status_line(cx));
        // The dialog's keyboard context is separate from the file workspace's shortcuts.
        let modal = self
            .video_conversion
            .clone()
            .filter(|_| convert_dialog)
            .map(IntoElement::into_any_element)
            .or(settings);
        let install_notices = crate::extensions::download_notice::render(window, cx);
        if modal.is_none() && install_notices.is_none() {
            return workspace.into_any_element();
        }
        div()
            .relative()
            .size_full()
            .child(workspace)
            // The sidebar peek and other workspace affordances paint in the deferred pass.
            .children(modal.map(|modal| gpui::deferred(modal).with_priority(5)))
            .children(install_notices)
            .into_any_element()
    }
}

/// How far the window's status bar reaches past the window's left, right and bottom edges, into
/// the invisible resize border Windows counts as part of the window.
const STATUS_REACH: f32 = 24.;

impl Workspace {
    pub(super) fn narrow_fused_sidebar(&self) -> bool {
        self.last_viewport_width < theme::scaled_px(640.)
    }

    pub(super) fn fusion_sidebar_width(&self) -> gpui::Pixels {
        let saved = theme::sidebar_base();
        let width = if saved == 0. {
            220.
        } else {
            saved.clamp(180., 360.)
        };
        theme::scaled_px(width)
            .min((self.last_viewport_width - theme::scaled_px(490.)).max(theme::scaled_px(180.)))
    }

    pub(super) fn visible_sidebar_width(&self, cx: &App) -> gpui::Pixels {
        if let Some(motion) = self.sidebar_width_motion {
            return motion.width(cx);
        }
        self.resting_sidebar_width(cx)
    }

    pub(super) fn resting_sidebar_width(&self, cx: &App) -> gpui::Pixels {
        if !self.tabs_horizontal(cx) && self.narrow_fused_sidebar() {
            px(0.)
        } else if self.layout_editor.is_none() && Self::sidebar_collapsed(cx) {
            theme::rail_w()
        } else if self.tabs_horizontal(cx) {
            theme::sidebar_full_width()
        } else {
            self.fusion_sidebar_width()
        }
    }
    /// The window's status bar for screen readers (#795): the active pane's status row, as one
    /// status bar along the window's bottom edge. NVDA's "read status bar" (NVDA+End) takes the
    /// element at the window's bottom-left corner and looks for a status bar among it and its
    /// parents; the panes' own rows start right of the sidebar, so it never found one. It reaches
    /// past the edges (the corner NVDA uses may be the window's outer one) and is 2 px tall
    /// inside, takes no pointer and draws nothing. Only while a screen reader is attached, and
    /// none while a page (Home or the Recycle Bin) is shown.
    fn render_status_line(&self, cx: &App) -> Option<AnyElement> {
        if !crate::a11y::active() || self.page_focus(cx).is_some() {
            return None;
        }
        let text = self.active_view().read(cx).status_line(cx)?;
        Some(
            div()
                .id("window-status")
                .debug_selector(|| "window-status".to_owned())
                .a11y(gpui::Role::Status, text)
                .absolute()
                .left(px(-STATUS_REACH))
                .right(px(-STATUS_REACH))
                .bottom(px(-STATUS_REACH))
                .h(px(STATUS_REACH + 2.))
                .into_any_element(),
        )
    }
}

impl Workspace {
    pub(super) fn virtual_toolbar(
        &self,
        path: AnyElement,
        end: Option<AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let horizontal = self.tabs_horizontal(cx);
        div()
            .id("virtual-toolbar")
            .when(!horizontal, |d| {
                d.window_control_area(gpui::WindowControlArea::Drag)
            })
            .debug_selector(move || {
                (if horizontal {
                    "virtual-toolbar"
                } else {
                    "title-row"
                })
                .to_owned()
            })
            .w_full()
            .min_w_0()
            .flex_none()
            .h(if horizontal {
                theme::h_ctx()
            } else {
                theme::h_bar()
            })
            .flex()
            .items_center()
            .children(self.narrow_sidebar_trigger(cx))
            .child(div().flex_1().min_w_0().child(path))
            .children(end)
            .when(!horizontal, |d| {
                d.child(
                    drag_area("caption-lead", cx)
                        .w(theme::scaled_px(72.))
                        .h_full()
                        .flex_none(),
                )
                .child(crate::explorer::caption_buttons(window))
            })
            .into_any_element()
    }

    fn narrow_sidebar_trigger(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        (!self.tabs_horizontal(cx) && self.narrow_fused_sidebar() && !self.narrow_sidebar_open)
            .then(|| {
                crate::explorer::ghost_button(
                    "sidebar-drawer-toggle",
                    crate::assets::Icon::PanelLeftOpen,
                    true,
                    t!("sidebar.expand"),
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.toggle_sidebar(&super::ToggleSidebar, window, cx);
                    }),
                )
                .into_any_element()
            })
    }

    fn virtual_look_action(&mut self, key: &str, cx: &mut Context<Self>) {
        if (self.home_open() || self.recycle_open())
            && self
                .active_view()
                .clone()
                .update(cx, |view, cx| view.page_look_action(key, cx))
        {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn virtual_look_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::explorer::preview::LookPage;
        let key = &event.keystroke;
        if key.key == "delete" && key.modifiers == gpui::Modifiers::none() {
            self.delete_preview_key(window, cx);
            return;
        }
        if key.modifiers
            == (gpui::Modifiers {
                control: true,
                ..Default::default()
            })
            && matches!(key.key.as_str(), "a" | "c" | "v" | "x")
            && self
                .active_view()
                .clone()
                .update(cx, |view, cx| view.quick_look_text_key(&key.key, cx))
        {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if key.modifiers != gpui::Modifiers::default()
            || !matches!(
                key.key.as_str(),
                "space" | "escape" | "up" | "down" | "left" | "right" | "pageup" | "pagedown"
            )
        {
            return;
        }
        let page = if self
            .home_focus(cx)
            .is_some_and(|focus| focus.is_focused(window))
        {
            self.home_here()
                .map(|page| LookPage::Home(page.view.clone()))
        } else if self.recycle_open()
            && self
                .recycle_focus(cx)
                .is_some_and(|focus| focus.is_focused(window))
        {
            self.pages
                .recycle
                .as_ref()
                .map(|page| LookPage::Recycle(page.view.clone()))
        } else {
            None
        };
        if let Some(page) = page
            && self.active_view().clone().update(cx, |explorer, cx| {
                explorer.page_look_key(page, &key.key, window, cx)
            })
        {
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn delete_preview_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.preview_delete_held {
            self.preview_delete_held = self
                .active_view()
                .clone()
                .update(cx, |view, cx| view.delete_quick_look(window, cx));
        }
        if self.preview_delete_held {
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(super) fn caption_tools_width(&self, window: &Window, cx: &App) -> gpui::Pixels {
        let controls = theme::h_ctl() * 3. + theme::s_2() * 2. + theme::s_8();
        let toggle = if self.narrow_fused_sidebar() {
            theme::h_ctl()
        } else {
            px(0.)
        };
        (window.viewport_size().width
            - self.visible_sidebar_width(cx)
            - controls
            - theme::scaled_px(72.)
            - toggle)
            .max(px(0.))
    }

    pub(super) fn page_toolbar_width(&self, window: &Window, cx: &App) -> gpui::Pixels {
        if self.tabs_horizontal(cx) {
            window.viewport_size().width - self.visible_sidebar_width(cx) - theme::paper_gap()
        } else {
            self.caption_tools_width(window, cx)
        }
    }

    pub(super) fn page_toolbar(
        &self,
        path: AnyElement,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = if self.tabs_horizontal(cx) {
            div().mr(theme::paper_gap()).child(path).into_any_element()
        } else {
            path
        };
        self.virtual_toolbar(path, None, window, cx)
    }

    fn render_caption(
        &self,
        horizontal: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !horizontal
            && !self.tabs[self.active].is_split()
            && self.page_shown()
            && self.layout_editor.is_none()
        {
            return None;
        }
        let mut caption = div()
            .id("title-row")
            .debug_selector(|| "title-row".to_owned())
            .window_control_area(gpui::WindowControlArea::Drag)
            .h(if horizontal {
                theme::h_tab_bar()
            } else {
                theme::h_bar()
            })
            .flex_none()
            .flex()
            .items_center()
            .w_full()
            .min_w_0();
        if horizontal {
            self.split_caption.clear();
            caption = caption.child(self.render_tab_strip(cx));
        } else {
            caption = caption.children(self.narrow_sidebar_trigger(cx));
            caption = if self.tabs[self.active].is_split() {
                caption.child(self.render_split_caption_toolbars(window, cx))
            } else if let Some((exit, t)) = self.active_split_exit(self.tabs[self.active].id, cx) {
                let (serial, side, caption_bar_width, caption_half, view) = (
                    exit.serial,
                    exit.side,
                    exit.caption_bar_width,
                    exit.caption_half,
                    exit.view.clone(),
                );
                caption.child(self.render_split_exit_caption_toolbars(
                    serial,
                    side,
                    caption_bar_width,
                    caption_half,
                    view,
                    t,
                    window,
                    cx,
                ))
            } else {
                self.split_caption.clear();
                let tools_width = self.caption_tools_width(window, cx);
                let tools = self.active_view().clone().update(cx, |view, cx| {
                    view.render_caption_toolbar(tools_width, window, cx)
                });
                caption.child(tools)
            };
        }
        Some(
            caption
                .child(
                    drag_area("caption-lead", cx)
                        .debug_selector(|| "caption-lead".to_owned())
                        .w(theme::scaled_px(72.))
                        .flex_none()
                        .h_full(),
                )
                .child(crate::explorer::caption_buttons_with_inset(
                    window,
                    if horizontal {
                        theme::horizontal_caption_inset()
                    } else {
                        px(0.)
                    },
                ))
                .into_any_element(),
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "balances caption address bar widths across left and right split panes"
    )]
    fn render_split_caption_toolbars(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let tab = &self.tabs[self.active];
        let left_view = tab.panes[0].view.clone();
        let right_view = tab.panes[1].view.clone();
        let pair = (left_view.entity_id(), right_view.entity_id());
        if self.split_caption.pair.get() != Some(pair) {
            self.split_caption.reset(Some(pair));
        }
        let sep = px(1.);
        let total = if self.split_caption.total.get() > px(0.) {
            self.split_caption.total.get()
        } else {
            self.caption_tools_width(window, cx)
        };
        let avail = (total - sep).max(px(0.));
        let half = avail / 2.;
        let render_side = |index: usize,
                           view: &gpui::Entity<crate::explorer::Explorer>,
                           cx: &mut Context<Self>| {
            if let Some(toolbar) = self.render_archive_pane_toolbar(view, cx) {
                let selector = if index == 0 {
                    "left-pane-toolbar"
                } else {
                    "right-pane-toolbar"
                };
                div()
                    .id(selector)
                    .debug_selector(move || selector.to_owned())
                    .flex_1()
                    .min_w_0()
                    .capture_any_mouse_down(cx.listener(
                        move |ws, _: &MouseDownEvent, window, cx| {
                            if ws.tabs[ws.active].active_pane != index {
                                ws.activate_pane(ws.active, index, window, cx);
                            }
                        },
                    ))
                    .child(toolbar)
                    .into_any_element()
            } else {
                view.clone()
                    .update(cx, |view, cx| view.render_caption_toolbar(half, window, cx))
            }
        };
        let left_toolbar = render_side(0, &left_view, cx);
        let right_toolbar = render_side(1, &right_view, cx);
        let left_bar = self.split_caption.left_bar.get();
        let right_bar = self.split_caption.right_bar.get();
        let addr_width = |view: &gpui::Entity<crate::explorer::Explorer>, cx: &App| {
            self.archive_address_width(view, cx)
                .unwrap_or_else(|| view.read(cx).path_bar_slot_width())
        };
        let left_addr = addr_width(&left_view, cx);
        let right_addr = addr_width(&right_view, cx);
        let left_w =
            (left_bar > px(0.) && right_bar > px(0.) && left_addr > px(0.) && right_addr > px(0.))
                .then(|| {
                    let left_chrome = (left_bar - left_addr).max(px(0.));
                    let right_chrome = (right_bar - right_addr).max(px(0.));
                    let addr_target = ((avail - left_chrome - right_chrome) / 2.).max(px(0.));
                    let min_addr = theme::scaled_px(64.);
                    let min_left = (left_chrome + min_addr).min(avail);
                    let max_left = (avail - right_chrome - min_addr).max(px(0.));
                    let raw_left = left_chrome + addr_target;
                    if min_left <= max_left {
                        raw_left.clamp(min_left, max_left)
                    } else {
                        raw_left.clamp(px(0.), avail)
                    }
                });
        let probe = |cell: std::rc::Rc<std::cell::Cell<gpui::Pixels>>| {
            gpui::canvas(
                move |b, window, _| {
                    let prev = cell.get();
                    if (b.size.width - prev).abs() > px(0.5) {
                        cell.set(b.size.width);
                        window.on_next_frame(|window, _| window.refresh());
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0()
        };
        let left_slot = div()
            .id(("split-caption-pane", left_view.entity_id().as_u64()))
            .relative()
            .h_full()
            .flex()
            .items_center()
            .when_some(left_w, |d, w| d.w(w).flex_none())
            .when(left_w.is_none(), |d| d.flex_1().min_w_0())
            .child(left_toolbar)
            .child(probe(std::rc::Rc::clone(&self.split_caption.left_bar)));
        let right_slot = div()
            .id(("split-caption-pane", right_view.entity_id().as_u64()))
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .child(right_toolbar)
            .child(probe(std::rc::Rc::clone(&self.split_caption.right_bar)));
        div()
            .id("split-caption-toolbars")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .child(left_slot)
            .child(div().w(sep).h(theme::s_16()).flex_none().bg(theme::line()))
            .child(right_slot)
            .child(probe(std::rc::Rc::clone(&self.split_caption.total)))
            .into_any_element()
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "renders the surviving toolbar alongside the sliding-out split toolbar ghost"
    )]
    fn render_split_exit_caption_toolbars(
        &self,
        serial: u64,
        side: usize,
        caption_bar_width: gpui::Pixels,
        caption_half: gpui::Pixels,
        view: Option<gpui::Entity<crate::explorer::Explorer>>,
        t: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let eased = crate::motion::ease_out_soft(t);
        let remain = (1. - eased).max(0.);
        let fade = (1. - crate::motion::ease_out_soft((t * 1.15).min(1.))).max(0.);
        let offset = px(crate::motion::SLIDE_LG * crate::motion::ease_in(t));
        let total = self.caption_tools_width(window, cx);
        let sep = px(1.);
        let closing_bar_w = if caption_bar_width > px(0.) {
            caption_bar_width
        } else {
            (total - sep).max(px(0.)) / 2.
        };
        let closing_visible_w = closing_bar_w * remain;
        let live_tools_w = (total - closing_visible_w - sep).max(px(0.));
        let live_slot = div()
            .id("split-caption-live")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .child(self.active_view().clone().update(cx, |view, cx| {
                view.render_caption_toolbar(live_tools_w, window, cx)
            }));
        let ghost_toolbar = view.map_or_else(
            || div().w(closing_bar_w).h_full().into_any_element(),
            |v| {
                let measure_w = if caption_half > px(0.) {
                    caption_half
                } else {
                    closing_bar_w
                };
                div()
                    .w(closing_bar_w)
                    .h_full()
                    .flex()
                    .items_center()
                    .child(v.update(cx, |v, cx| v.render_caption_toolbar(measure_w, window, cx)))
                    .into_any_element()
            },
        );
        let ghost_slot = div()
            .id(("split-caption-exit", serial))
            .debug_selector(|| "split-caption-exit".to_owned())
            .w(closing_visible_w)
            .h_full()
            .flex_none()
            .overflow_hidden()
            .flex()
            .items_center()
            .when(side == 0, gpui::Styled::justify_end)
            .opacity(fade)
            .child(crate::motion::inert(
                div()
                    .relative()
                    .w(closing_bar_w)
                    .h_full()
                    .flex_none()
                    .flex()
                    .items_center()
                    .left(if side == 0 { -offset } else { offset })
                    .child(ghost_toolbar),
            ));
        let divider = div()
            .w(sep)
            .h(theme::s_16())
            .flex_none()
            .bg(theme::line())
            .opacity(fade);
        let row = div()
            .id("split-caption-exit-row")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center();
        if side == 0 {
            row.child(ghost_slot).child(divider).child(live_slot)
        } else {
            row.child(live_slot).child(divider).child(ghost_slot)
        }
        .into_any_element()
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the strip's layout, read top to bottom"
    )]
    fn render_tab_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // The active tab's highlight travels to the new one when it changes (#605).
        let active = self.tabs.get(self.active).map(|t| t.id);
        self.sidebar.read(cx).tabs_glide.target(active.as_ref());
        let slots = self
            .tab_lifecycle
            .slots(self.tabs.iter().map(|tab| tab.id), cx);
        let indices: std::rc::Rc<[_]> = slots
            .iter()
            .map(|slot| match slot {
                TabSlot::Live { index, .. } => Some(*index),
                TabSlot::Leaving { .. } => None,
            })
            .collect();
        let workspace_label = self.workspace_label(cx);
        let label_shown = workspace_label.is_some();
        let strip_w = {
            let measured = self.strip.outer_width.get();
            if measured > px(0.) {
                measured
            } else {
                (self.last_viewport_width
                    - theme::rail_w()
                    - theme::scaled_px(72.)
                    - theme::h_ctl() * 3.)
                    .max(px(0.))
            }
        };
        let label_w = if label_shown {
            self.strip.workspace_label_width.get()
        } else {
            px(0.)
        };
        // Non-tab chrome in `tab-strip` (excluding scroll buttons so overflow does not oscillate):
        // pr(s_8) + new-tab(h_ctl) + drag-min(s_4) + workspaces(h_ctl_xs) + 3 gaps(s_4),
        // plus workspace_label + gap when shown. Leave 0.5 px slack to avoid rounding overflow.
        let chrome = theme::s_8()
            + theme::h_ctl()
            + theme::s_4()
            + theme::h_ctl_xs()
            + theme::s_4() * 3.
            + if label_shown {
                label_w + theme::s_4()
            } else {
                px(0.)
            };
        let budget = (strip_w - chrome - px(0.5)).max(px(0.));
        let max_w = theme::scaled_px(tabstrip::TAB_MAX_W);
        let min_w = theme::scaled_px(tabstrip::TAB_MIN_W);
        let pinned_w = theme::scaled_px(tabstrip::TAB_PINNED_W);
        let tab_gap = theme::s_4();
        // Reserve each tab's minimum first, then distribute the rest in
        // proportion to its measured demand. Gaps and leaving tabs are fixed.
        let rows = &self.sidebar.read(cx).props.tabs.rows;
        let sizes: Vec<_> = rows
            .iter()
            .map(|row| {
                let floor = if row.pinned { pinned_w } else { min_w };
                let weight = (row.preferred_width - floor).max(px(0.)) / (max_w - min_w);
                let fallback = if row.pinned { max_w } else { pinned_w };
                (floor, weight, fallback)
            })
            .collect();
        let allocate = |pin_target: Option<gpui::Pixels>| {
            let mut fixed = px(0.);
            let mut units = 0.;
            for slot in &slots {
                match slot {
                    TabSlot::Live { index, amount } => {
                        let tab = &self.tabs[*index];
                        let (floor, weight, fallback) = sizes[*index];
                        let animated = pin_target.and_then(|unit| {
                            self.tab_lifecycle.pin_width(
                                tab.id,
                                floor + unit * weight,
                                fallback,
                                cx,
                            )
                        });
                        let width = if let Some(width) = animated {
                            width
                        } else {
                            units += weight * *amount;
                            floor
                        };
                        fixed += (width + tab_gap) * *amount;
                    }
                    TabSlot::Leaving { tab, amount } => {
                        fixed += (tab.width.unwrap_or(max_w) + tab_gap) * *amount;
                    }
                }
            }
            tabstrip::unpinned_tab_width(budget, fixed, units, max_w - min_w, px(0.))
        };
        let target_unit = allocate(None);
        let unit = if self.tab_lifecycle.has_pin_resizing() {
            allocate(Some(target_unit))
        } else {
            target_unit
        };
        let tabs: Vec<AnyElement> = slots
            .into_iter()
            .enumerate()
            .map(|(slot_index, slot)| {
                let (index, amount) = match slot {
                    TabSlot::Live { index, amount } => (index, amount),
                    TabSlot::Leaving { tab, amount } => {
                        let width = tab.width.unwrap_or(max_w);
                        return div()
                            .id(("tab-exit", tab.id))
                            .debug_selector(|| "horizontal-tab-exit".to_owned())
                            .flex_none()
                            .w(width * amount)
                            .overflow_hidden()
                            .opacity(amount)
                            .mr(theme::s_4() * amount)
                            .child(tab.render(true))
                            .into_any_element();
                    }
                };
                let tab = &self.tabs[index];
                let divider = index + 1 < self.tabs.len()
                    && !self.strip_close_shown(index)
                    && !self.strip_close_shown(index + 1);
                let (floor, weight, fallback) = sizes[index];
                let animated = self.tab_lifecycle.pin_width(
                    tab.id,
                    floor + target_unit * weight,
                    fallback,
                    cx,
                );
                let resizing = animated.is_some();
                let width = animated.unwrap_or(floor + unit * weight);
                let row = self.sidebar.update(cx, |s, cx| {
                    s.render_tab(
                        index,
                        self.strip_close_shown(index),
                        crate::media::visible_scroll_row(&self.strip.scroll, slot_index),
                        cx,
                    )
                });
                div()
                    .id(("strip-tab-slot", tab.id))
                    .debug_selector(move || format!("horizontal-tab-slot-{index}"))
                    .relative()
                    .flex_none()
                    .w(width * amount)
                    .mr(theme::s_4() * amount)
                    .when(amount < 1., |d| d.overflow_hidden().opacity(amount))
                    .when(resizing && amount >= 1., gpui::Styled::overflow_hidden)
                    .child(row)
                    .when(index + 1 < self.tabs.len(), |d| {
                        use gpui::AnimationExt as _;
                        let line = div().h(theme::s_16()).w(px(1.)).bg(theme::line());
                        let target = f32::from(u8::from(divider));
                        d.child(
                            div()
                                .absolute()
                                .right(-theme::s_2())
                                .top_1_2()
                                .mt(-theme::s_8())
                                .child(
                                    line.with_spring(
                                        ("tab-divider", tab.id),
                                        gpui::SpringAnimation::new(gpui::SpringConfig::new(
                                            900., 60., 1.,
                                        ))
                                        .to(target),
                                        |line, alpha| line.opacity(alpha.clamp(0., 1.)),
                                    ),
                                ),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        // Reveal the active tab as the strip changes.
        let scroll = &self.strip.scroll;
        // Again when the strip changes width (the window was made narrower, say).
        let active_slot = indices
            .iter()
            .position(|index| *index == Some(self.active))
            .unwrap_or(self.active);
        let moving_active = active.is_some_and(|id| {
            self.tab_lifecycle.is_opening(id) || self.tab_lifecycle.is_pin_resizing(id)
        });
        let reveal = (active_slot, scroll.bounds().size.width);
        if moving_active || self.strip.revealed.get() != Some(reveal) {
            // Once the tabs were laid out (the first frame after opening has no places yet).
            if scroll.bounds_for_item(active_slot).is_some() {
                self.strip.revealed.set(Some(reveal));
                scroll.scroll_to_item(active_slot);
            } else if reveal.1 <= px(0.) {
                // Not laid out yet: once more next frame (never in a loop).
                cx.notify();
            }
        }
        // Tabs cut off: scroll buttons at both ends of the tabs say so and step to them (#541).
        let edges = tabstrip::StripEdges::of(scroll);
        div()
            .id("tab-strip")
            .debug_selector(|| "tab-strip".to_owned())
            .relative()
            .child(self.tab_area_recorder(tabmove::AreaPart::Strip))
            .a11y(gpui::Role::TabList, self.tabs_label(cx))
            // Dropping a tab between tabs or on the empty space to the right moves it to the end.
            .on_drop(cx.listener(Self::drop_tab_at_end))
            .h(theme::h_tab_bar())
            // Leave slightly more room above the tab controls while keeping the native
            // caption buttons in the full-height, flush window-control area beside them.
            .pt(theme::horizontal_caption_inset())
            .pr(theme::s_8())
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(theme::s_4())
            .when(edges.overflow, |d| {
                d.child(Self::strip_scroll_button(false, edges.back, cx))
            })
            // Under the tabs: where the active tab's highlight travels.
            .child(self.sidebar.read(cx).tabs_glide.layer(scroll.clone()))
            // A drag resting at either end scrolls the tabs that way.
            .children(crate::explorer::edge_scroller(
                scroll.clone(),
                crate::explorer::ScrollAxis::Horizontal,
                cx,
            ))
            // Too many tabs to fit: they scroll sideways (the wheel scrolls them too) instead of
            // the last ones being cut off.
            .child(
                div()
                    .id("tab-strip-tabs")
                    .debug_selector(|| "tab-strip-tabs".to_owned())
                    .h_full()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .overflow_x_scroll()
                    .track_scroll(scroll)
                    .children(tabs),
            )
            .when(edges.overflow, |d| {
                d.child(Self::strip_scroll_button(true, edges.forward, cx))
            })
            .child(
                crate::components::IconButton::new(
                    "strip-new-tab",
                    crate::assets::Icon::Plus,
                    t!("sidebar.new_tab"),
                )
                .accent_ink()
                .key_stop()
                .into_div()
                .aria_keyshortcuts("Ctrl+T")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.open_palette(&OpenPalette, window, cx);
                })),
            )            .child(
                drag_area("strip-drag", cx)
                    .flex_1()
                    .min_w(theme::s_4())
                    .h_full(),
            )
            // The saved workspace this window shows, muted before its button (#269).
            .children(workspace_label.map(|label| {
                let width_cell = std::rc::Rc::clone(&self.strip.workspace_label_width);
                let drawn = width_cell.get();
                div()
                    .relative()
                    .flex_none()
                    .max_w(crate::theme::scaled_px(160.))
                    .child(label)
                    .child(
                        gpui::canvas(
                            move |bounds, window, _| {
                                if (bounds.size.width - drawn).abs() > px(0.5) {
                                    width_cell.set(bounds.size.width);
                                    window.on_next_frame(|window, _| window.refresh());
                                }
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
            }))
            .child(Self::workspaces_button(cx.entity().downgrade()))
            // After the tabs, so it reads their layout of this frame.
            .child(self.strip_watch(edges, indices))
            .child(drag_area("strip-top-edge", cx).absolute().top_0().left_0().right_0().h(theme::s_2()))
    }
}
