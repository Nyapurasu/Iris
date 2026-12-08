use super::*;
use gpui::{AnyElement, ClipboardItem, MouseButton, Pixels, Point, img, uniform_list};
use std::ops::Range;

enum MenuCommand {
    Open,
    Reveal,
    CopyPath,
    Admin,
    Callback(String),
}

pub(super) const fn zoom(step: u8) -> f32 {
    match step {
        0 => 1.,
        1 => 1.2,
        _ => 1.4,
    }
}

pub(super) const fn width(preview: bool) -> f32 {
    if preview { 832. } else { 640. }
}

impl Popup {
    fn px(&self, value: f32) -> Pixels {
        theme::scaled_px(value * zoom(self.options.size))
    }

    fn visible_limit(&self) -> usize {
        usize::from(self.options.visible_rows)
    }

    fn geometry(&mut self, empty: bool, window: &Window, cx: &Context<Self>) {
        let n = self.rows.len().min(self.visible_limit());
        let panel = if empty {
            0.
        } else if n == 0 {
            36.
        } else {
            let minimum = if !self.options.preview {
                0.
            } else if self.rows.iter().take(n).any(|r| r.file.is_some()) {
                184.
            } else {
                124.
            };
            (50. * n as f32 + 4.).max(minimum)
        };
        let height = 52. + panel;
        let height = if self.confirm.is_open() || self.confirm.is_dismissing() {
            height.max(184.)
        } else {
            height
        };
        let dims = (self.px(width(self.options.preview)), self.px(height));
        if self.geometry == Some(dims) {
            return;
        }
        self.geometry = Some(dims);
        if let (Some(hwnd), Some(frame)) = (
            crate::explorer::Explorer::owner_from(window),
            self.monitor.and_then(|id| {
                platform::frame(id, dims.0.into(), dims.1.into(), self.options.position)
            }),
        ) {
            cx.foreground_executor()
                .spawn(async move {
                    platform::center_window(hwnd, frame);
                })
                .detach();
        }
    }
    fn icon(&self, row: &Row, side: bool, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let side_edge = if self.rows.len() <= 2 { 64. } else { 80. };
        let edge = self.px(if side {
            side_edge
        } else if matches!(row.target, Target::App(_) | Target::System(_)) {
            24.
        } else {
            28.
        });
        let art = self
            .visuals
            .as_ref()
            .and_then(|v| v.image(row, side, edge, window, cx))
            .map_or_else(
                || row.fallback(edge),
                |image| {
                    img(image)
                        .size(edge)
                        .object_fit(gpui::ObjectFit::Contain)
                        .flex_none()
                        .into_any_element()
                },
            );
        if !side && matches!(row.target, Target::App(_) | Target::System(_)) {
            return div()
                .size(self.px(34.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::r_8())
                .bg(theme::wash())
                .child(art)
                .into_any_element();
        }
        art
    }
    fn row(&self, ix: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let row = &self.rows[ix];
        let active = ix == self.selected;
        let is_command = !matches!(row.target, Target::File(_));
        let badge = div()
            .flex_none()
            .px(self.px(6.))
            .py(self.px(1.))
            .rounded(theme::r_4())
            .text_size(self.px(10.5))
            .map(|d| match row.target {
                Target::App(_) => d
                    .bg(theme::list_selection(false))
                    .text_color(theme::signal()),
                Target::System(_) | Target::Callback => {
                    d.bg(theme::wash_strong()).text_color(theme::text_muted())
                }
                Target::File(_) => d.bg(theme::wash()).text_color(theme::text_subtle()),
            })
            .child(row.category());
        let subline = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(self.px(6.))
            .child(badge)
            .when_some(
                match &row.target {
                    Target::File(path) => Some(path),
                    _ => None,
                },
                |d, path| d.child(self.path_detail(path)),
            );
        div()
            .id(("plugin-search-popup-row", ix))
            .a11y(gpui::Role::ListBoxOption, row.label.clone())
            .flex()
            .items_center()
            .gap(self.px(10.))
            .px(self.px(12.))
            .w_full()
            .h(self.px(50.))
            .cursor_pointer()
            .relative()
            .child(crate::motion::selection_mark(
                active,
                div().bg(theme::list_selection(true)),
            ))
            .when(!active, |d| d.hover(|d| d.bg(theme::wash())))
            .child(self.icon(row, false, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(self.px(2.))
                    .child(
                        div()
                            .truncate()
                            .when(is_command, |d| d.font_weight(theme::FW_STRONG))
                            .child(row.label.clone()),
                    )
                    .child(subline),
            )
            .when(ix < self.visible_limit(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(self.px(11.))
                        .text_color(theme::text_subtle())
                        .child(format!("Alt+{}", ix + 1)),
                )
            })
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.menu.is_none() && this.selected != ix {
                    this.selected = ix;
                    this.navigator_moved = true;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.select(ix, cx);
                    this.menu = Some(event.position);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if ix != this.selected {
                    this.select(ix, cx);
                }
                this.menu = None;
                this.choose(window, cx);
            }))
            .into_any_element()
    }

    fn path_detail(&self, path: &Path) -> impl IntoElement {
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_size(self.px(11.))
            .text_color(theme::text_subtle())
            .child(path.to_string_lossy().into_owned())
    }

    fn visible_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if let Some(v) = &mut self.visuals {
            v.metadata(&self.rows, range.clone(), self.selected);
        }
        self.fetch_near_end(range.end, cx);
        range.map(|ix| self.row(ix, window, cx)).collect()
    }
    pub(super) fn sync_embedded(&mut self, window: &Window, cx: &mut Context<Self>) {
        let selected = self
            .rows
            .get(self.selected)
            .filter(|_| self.options.preview)
            .and_then(|row| match (&row.target, row.file) {
                (Target::File(path), Some(_)) => Some(path),
                _ => None,
            });
        if self
            .embedded
            .as_ref()
            .is_some_and(|(path, _, _)| Some(path) == selected)
        {
            return;
        }
        self.embedded = None;
        let Some(path) = selected else {
            return;
        };
        if self
            .visuals
            .as_ref()
            .and_then(|v| v.entry(path))
            .is_some_and(iris_core::Entry::is_cloud_placeholder)
        {
            return;
        }
        let Some(services) = services(cx) else {
            return;
        };
        // The preview reader validates the selected path itself. List metadata can arrive later.
        let preview = cx.new(|cx| crate::explorer::EmbeddedPreview::for_popup(services, cx));
        preview.update(cx, |preview, cx| {
            preview.select(0, Some(path.clone()), window, cx);
        });
        let observer = cx.observe(&preview, |_, _, cx| cx.notify());
        self.embedded = Some((path.clone(), preview, observer));
    }
    fn preview_meta(&self, row: &Row) -> AnyElement {
        div()
            .flex_none()
            .pt(self.px(4.))
            .border_t_1()
            .border_color(theme::line())
            .flex()
            .flex_col()
            .gap(self.px(2.))
            .child(
                div()
                    .truncate()
                    .text_size(self.px(11.))
                    .text_color(theme::text_subtle())
                    .child(row.category()),
            )
            .when_some(
                match (&row.target, row.file) {
                    (Target::File(path), Some(facts)) => Some((path, facts)),
                    _ => None,
                },
                |meta, (path, facts)| {
                    let entry = self.visuals.as_ref().and_then(|v| v.entry(path));
                    let time = |at: Option<std::time::SystemTime>| {
                        at.map_or_else(|| "—".to_owned(), |t| self.shell.format_time(t))
                    };
                    let line = |label: String, value: String| {
                        div()
                            .flex()
                            .flex_none()
                            .gap(self.px(8.))
                            .text_size(self.px(11.))
                            .text_color(theme::text_subtle())
                            .child(
                                div()
                                    .text_color(theme::text_subtle())
                                    .flex_none()
                                    .child(label),
                            )
                            .child(div().min_w_0().flex_1().truncate().child(value))
                    };
                    let location = path.parent().unwrap_or(path).display().to_string();
                    meta.child(line(t!("col.location").into_owned(), location))
                        .when(!facts.folder, |d| {
                            d.child(line(
                                t!("col.size").into_owned(),
                                iris_core::format::format_size(
                                    entry.map_or(facts.bytes, |e| e.size),
                                ),
                            ))
                        })
                        .child(line(
                            t!("col.created").into_owned(),
                            time(entry.and_then(|e| e.created)),
                        ))
                        .child(line(
                            t!("col.modified").into_owned(),
                            time(
                                entry
                                    .and_then(|e| e.modified)
                                    .or_else(|| facts.modified.and_then(super::unix_time)),
                            ),
                        ))
                },
            )
            .into_any_element()
    }
    fn preview(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let row = &self.rows[self.selected];
        let content = self
            .embedded
            .as_ref()
            .filter(|(_, e, _)| e.read(cx).active())
            .map(|(_, e, _)| e.clone());
        let pane = div()
            .id("plugin-search-popuppreview")
            .w(gpui::relative(0.43))
            .min_w_0()
            .h_full()
            .border_l_1()
            .border_color(theme::line())
            .overflow_y_scroll()
            .px(self.px(14.))
            .py(self.px(8.))
            .flex()
            .flex_col()
            .gap(self.px(4.))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .min_h_0()
                    .gap(self.px(6.))
                    .child(content.map_or_else(
                        || self.icon(row, true, window, cx),
                        |e| {
                            div()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .overflow_hidden()
                                .child(e)
                                .into_any_element()
                        },
                    ))
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .font_weight(theme::FW_STRONG)
                            .child(row.label.clone()),
                    ),
            )
            .child(self.preview_meta(row));
        pane.into_any_element()
    }
    fn context_menu(
        &self,
        point: Point<Pixels>,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.rows.get(self.selected) else {
            return div().into_any_element();
        };
        let mut commands = vec![(MenuCommand::Open, t!("menu.open"), Icon::Open)];
        let can_open = self.target_allowed(&row.target, cx);
        match &row.target {
            Target::App(id) if can_open => {
                if desktop::application(id, cx).is_some_and(|app| app.path.is_some()) {
                    commands.push((
                        MenuCommand::Reveal,
                        t!("menu.open_file_location"),
                        Icon::Folder,
                    ));
                }
                if permissions::allowed(&self.plugin, Permission::DesktopActions, cx) {
                    commands.push((
                        MenuCommand::Admin,
                        t!("plugins.desktop.run_as_admin"),
                        Icon::Bolt,
                    ));
                }
            }
            Target::File(_) if can_open => {
                commands.push((
                    MenuCommand::Reveal,
                    t!("menu.open_file_location"),
                    Icon::Folder,
                ));
                commands.push((MenuCommand::CopyPath, t!("menu.copy_path"), Icon::CopyPath));
            }
            _ => {}
        }
        commands.extend(row.actions.iter().map(|action| {
            (
                MenuCommand::Callback(action.id.clone()),
                action.label.clone().into(),
                Icon::Settings,
            )
        }));
        let width = self.px(200.);
        let height = self.px(30. * commands.len() as f32 + 4.);
        let viewport = window.viewport_size();
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, _, cx| {
                    view.menu = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(point.x.min(viewport.width - width).max(gpui::px(0.)))
                    .top(point.y.min(viewport.height - height).max(gpui::px(0.)))
                    .w(width)
                    .py(self.px(2.))
                    .map(|d| theme::frosted_surface(d, theme::r_4(), theme::elev_menu(), true))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(commands.into_iter().enumerate().map(
                        |(index, (command, label, icon))| {
                            div()
                                .id(("popup-menu", index))
                                .h(self.px(30.))
                                .flex()
                                .items_center()
                                .px(self.px(12.))
                                .cursor_pointer()
                                .hover(|d| d.bg(theme::wash()))
                                .gap(self.px(8.))
                                .child(svg().path(icon.path()).size(self.px(16.)))
                                .child(label.into_owned())
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    view.menu_action(&command, window, cx);
                                }))
                        },
                    ))
                    .map(|d| crate::motion::appear_in_place(d, "plugin-search-menu-enter")),
            )
            .into_any_element()
    }

    fn menu_action(&mut self, command: &MenuCommand, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let Some(row) = self.rows.get(self.selected).cloned() else {
            return;
        };
        if !allowed(&self.plugin, cx) {
            return;
        }
        match command {
            MenuCommand::Open => self.choose(window, cx),
            MenuCommand::Reveal => self.reveal(row.as_ref(), window, cx),
            MenuCommand::CopyPath => {
                if let Target::File(path) = &row.target {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
                }
            }
            MenuCommand::Admin => self.open_elevated(&row, window, cx),
            MenuCommand::Callback(id) => self.event(id, Some(row.id), cx),
        }
        cx.notify();
    }

    fn reveal_result(&mut self, _: &RevealResult, window: &mut Window, cx: &mut Context<Self>) {
        if !self.confirm.is_open() {
            self.menu_action(&MenuCommand::Reveal, window, cx);
        }
    }
    fn quick_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if !self.confirm.is_open()
            && mods.alt
            && !mods.control
            && !mods.shift
            && !mods.platform
            && let Some(n) = key
                .key
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=self.visible_limit()).contains(n) && *n <= self.rows.len())
        {
            if self.selected != n - 1 {
                self.select(n - 1, cx);
            }
            self.choose(window, cx);
            cx.stop_propagation();
        }
    }
    fn search_bar(&self, empty: bool) -> impl IntoElement + use<> {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(self.px(12.))
            .px(self.px(16.))
            .h(self.px(52.))
            .border_b_1()
            .border_color(if empty {
                gpui::transparent_black().into()
            } else {
                theme::line()
            })
            .child(
                svg()
                    .path(Icon::Search.path())
                    .size(self.px(20.))
                    .flex_none()
                    .text_color(theme::text_subtle()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(self.px(20.))
                    .line_height(self.px(20.))
                    .text_size(self.px(15.))
                    .mb(self.px(2.))
                    .flex()
                    .items_center()
                    .child(self.input.clone()),
            )
            .when_some(self.clock.clone(), |d, clock| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(self.px(12.))
                        .text_color(theme::text_subtle())
                        .child(clock),
                )
            })
    }
    fn empty_message(&self) -> String {
        if self.status.is_empty() {
            t!("palette.no_match").into_owned()
        } else {
            self.status.clone()
        }
    }
}

impl Render for Popup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.input.read(cx).committed_text().trim().is_empty()
            && (!self.options.show_empty || self.rows.is_empty());
        self.geometry(empty, window, cx);
        if !self.rows.is_empty()
            && self.visuals.is_none()
            && permissions::allowed(&self.plugin, Permission::FileMedia, cx)
        {
            self.visuals = visuals::Visuals::new(cx);
        }
        if let Some(v) = &self.visuals {
            v.drawing(window, cx);
        }
        if self.options.clock != 0 && self.clock.is_none() {
            let mode = self.options.clock;
            self.clock = Some(cx.new(|cx| clock::Clock::new(mode, cx)));
        }
        self.sync_embedded(window, cx);
        let mut root = div()
            .relative()
            .size_full()
            .ui_font()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(if self.options.follow_material && theme::mica() {
                theme::frame()
            } else {
                theme::overlay()
            })
            .text_color(theme::text())
            .text_size(self.px(14.))
            .id("plugin-search-popup")
            .a11y(gpui::Role::Dialog, self.options.title.clone())
            .a11y_announce(|| self.rows.get(self.selected).map(|r| r.label.clone()))
            .key_context("PluginSearchPopup")
            .on_key_down(cx.listener(Self::quick_key))
            .on_action(cx.listener(|this, _: &Previous, _, cx| {
                this.select(this.selected.saturating_sub(1), cx);
            }))
            .on_action(cx.listener(|this, _: &Next, _, cx| {
                this.select(
                    (this.selected + 1).min(this.rows.len().saturating_sub(1)),
                    cx,
                );
            }))
            .on_action(cx.listener(Self::reveal_result))
            .child(self.search_bar(empty));
        if !empty && !self.rows.is_empty() {
            let list = uniform_list(
                "plugin-search-popuplist",
                self.rows.len(),
                cx.processor(Self::visible_rows),
            )
            .w_full()
            .track_scroll(&self.scroll)
            .flex_1();
            let needs_scroll = self.rows.len() > self.visible_limit()
                || self.scroll.0.borrow().base_handle.max_offset().y > gpui::px(2.);
            let results = div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .child(list)
                .when(needs_scroll, |d| {
                    d.child(crate::scrollbar::scrollbar(
                        self.scroll.0.borrow().base_handle.clone(),
                        std::rc::Rc::clone(&self.drag),
                    ))
                });
            root = root.child(
                div()
                    .flex()
                    .min_h_0()
                    .flex_1()
                    .child(results)
                    .when(self.options.preview, |d| d.child(self.preview(window, cx))),
            );
            if let Some(point) = self.menu {
                root = root.child(self.context_menu(point, window, cx));
            }
        } else if !empty {
            root = root.child(
                div()
                    .px(self.px(16.))
                    .flex_1()
                    .flex()
                    .items_center()
                    .text_color(theme::text_subtle())
                    .child(self.empty_message()),
            );
        }
        div()
            .relative()
            .size_full()
            .child(crate::motion::appear_in_place(root, "plugin-search-enter"))
            .children(self.confirm_overlay(cx))
    }
}
