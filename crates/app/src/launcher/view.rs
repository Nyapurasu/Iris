use super::*;
use gpui::{AnyElement, ClipboardItem, MouseButton, Pixels, Point, img, uniform_list};
use std::ops::Range;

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

const SEARCH_HEIGHT: f32 = 52.;
const FORMATS_HEIGHT: f32 = 34.;
const ROW_HEIGHT: f32 = 50.;

pub(super) const fn search_height(formats: bool) -> f32 {
    SEARCH_HEIGHT + if formats { FORMATS_HEIGHT } else { 0. }
}

impl Launcher {
    fn px(&self, value: f32) -> Pixels {
        theme::scaled_px(value * zoom(self.prefs.launcher_size))
    }

    fn geometry(&mut self, empty: bool, show_formats: bool, window: &Window, cx: &Context<Self>) {
        let panel = if empty {
            0.
        } else {
            let visible_rows = self.rows.len().clamp(
                usize::from(LauncherResults::MIN_VISIBLE_ROWS),
                self.visible_limit(),
            );
            ROW_HEIGHT * visible_rows as f32 + 4.
        };
        let panel = if show_formats && self.format_bar.is_open() {
            panel.max(crate::search_formats::MENU_HEIGHT)
        } else {
            panel
        };
        let height = search_height(show_formats) + panel;
        let height = if self.confirm.is_some() {
            height.max(184.)
        } else {
            height
        };
        let dims = (self.px(width(self.prefs.preview)), self.px(height));
        if self.geometry == Some(dims) {
            return;
        }
        self.geometry = Some(dims);
        if let (Some(hwnd), Some(frame)) = (
            crate::explorer::Explorer::owner_from(window),
            self.monitor.and_then(|id| {
                platform::frame(id, dims.0.into(), dims.1.into(), self.prefs.position)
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
        } else if matches!(
            row.target,
            Target::App(_) | Target::System(_) | Target::SearchSettings
        ) {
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
        if !side
            && matches!(
                row.target,
                Target::App(_) | Target::System(_) | Target::SearchSettings
            )
        {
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
    fn row_badge(&self, row: &Row) -> gpui::Div {
        div()
            .flex_none()
            .px(self.px(6.))
            .py(self.px(1.))
            .rounded(theme::r_4())
            .text_size(self.px(10.5))
            .map(|d| match row.target {
                Target::App(_) => d
                    .bg(theme::list_selection(false))
                    .text_color(theme::signal()),
                Target::System(_) | Target::SearchSettings => {
                    d.bg(theme::wash_strong()).text_color(theme::text_muted())
                }
                Target::File(_) => d.bg(theme::wash()).text_color(theme::text_subtle()),
            })
            .child(row.category())
    }
    fn row_title_line(&self, ix: usize, row: &Row, is_command: bool, pinned: bool) -> gpui::Div {
        div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(self.px(5.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when(is_command, |d| d.font_weight(theme::FW_STRONG))
                    .child(row.label.clone()),
            )
            .when(pinned, |d| {
                d.child(
                    svg()
                        .path(Icon::Pin.path())
                        .size(self.px(12.))
                        .flex_none()
                        .text_color(theme::signal())
                        .debug_selector(move || format!("launcher-pin-badge-{ix}")),
                )
            })
    }
    fn row(&self, ix: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let row = &self.rows[ix];
        let active = ix == self.selected;
        let is_command = !matches!(row.target, Target::File(_));
        let pinned = self.is_pinned_for_query(row, cx);
        let subline = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap(self.px(6.))
            .child(self.row_badge(row))
            .when(!is_command, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(self.px(11.))
                        .text_color(theme::text_subtle())
                        .child(row.detail.clone()),
                )
            });
        div()
            .id(("launcher-row", ix))
            .a11y(gpui::Role::ListBoxOption, row.label.clone())
            .flex()
            .items_center()
            .gap(self.px(10.))
            .px(self.px(12.))
            .w_full()
            .h(self.px(ROW_HEIGHT))
            .cursor_pointer()
            .relative()
            .child(crate::motion::selection_mark(
                active,
                div().rounded(theme::r_4()).bg(theme::list_selection(true)),
            ))
            .child(self.icon(row, false, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(self.px(2.))
                    .child(self.row_title_line(ix, row, is_command, pinned))
                    .child(subline),
            )
            .when(ix < self.visible_limit(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(self.px(11.))
                        .text_color(theme::text_subtle())
                        .child(format!("Alt+{}", (ix + 1) % 10)),
                )
            })
            .on_mouse_move(
                cx.listener(move |this, event: &gpui::MouseMoveEvent, window, cx| {
                    if this.record_pointer(event.position, window)
                        && this.menu.is_none()
                        && this.selected != ix
                    {
                        this.selected = ix;
                        this.navigated = true;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.select(ix, cx);
                    this.menu_closing = None;
                    this.menu_serial += 1;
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
    fn sync_embedded(&mut self, window: &Window, cx: &mut Context<Self>) {
        let selected = self
            .rows
            .get(self.selected)
            .filter(|_| self.prefs.preview)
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
            .and_then(|visuals| visuals.entry(path))
            .is_some_and(iris_core::Entry::is_cloud_placeholder)
        {
            return;
        }
        let Some(services) = cx.try_global::<LauncherServices>().map(|s| s.0.clone()) else {
            return;
        };
        let preview = cx.new(|cx| crate::explorer::EmbeddedPreview::for_popup(services, cx));
        preview.update(cx, |preview, cx| {
            preview.select(0, Some(path.clone()), window, cx);
        });
        let observer = cx.subscribe(
            &preview,
            |_, _, event: &crate::explorer::PreviewStatusEvent, cx| {
                if event.request_id == 0 && event.status != "cleared" {
                    cx.notify();
                }
            },
        );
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
                    meta.child(line(t!("col.location").into_owned(), row.detail.clone()))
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
                            time(entry.and_then(|e| e.modified).or(facts.modified)),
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
        let content = content.map_or_else(
            || self.icon(row, true, window, cx),
            |preview| {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(preview)
                    .into_any_element()
            },
        );
        crate::explorer::popup_preview_column(
            "launcher-preview",
            zoom(self.prefs.launcher_size),
            row.label.clone().into(),
            content,
            self.preview_meta(row),
        )
    }
    fn menu_commands(&self, cx: &Context<Self>) -> Vec<(usize, String, Icon, bool)> {
        let mut commands = vec![(
            0,
            if self.mode == Mode::Exclude {
                t!("launcher.exclude").into_owned()
            } else {
                t!("menu.open").into_owned()
            },
            if self.mode == Mode::Exclude {
                Icon::EyeOff
            } else {
                Icon::Open
            },
            false,
        )];
        if self.mode == Mode::Search
            && let Some(row) = self.rows.get(self.selected)
        {
            match &row.target {
                Target::App(id) => {
                    if self.catalog.read(cx).locations.contains_key(id) {
                        commands.push((
                            2,
                            t!("menu.open_file_location").into_owned(),
                            Icon::Folder,
                            false,
                        ));
                    }
                    commands.push((
                        1,
                        t!("launcher.run_as_admin").into_owned(),
                        Icon::Bolt,
                        false,
                    ));
                }
                Target::File(_) => {
                    commands.push((
                        2,
                        t!("menu.open_file_location").into_owned(),
                        Icon::Folder,
                        false,
                    ));
                    commands.push((3, t!("menu.copy_path").into_owned(), Icon::CopyPath, false));
                }
                _ => {}
            }
            if row.exclusion().is_some() {
                commands.push((4, t!("launcher.exclude").into_owned(), Icon::EyeOff, false));
            }
            if !self.input.read(cx).committed_text().trim().is_empty()
                && row.target.pin_key().is_some()
            {
                let pinned = self.is_pinned_for_query(row, cx);
                let label = if pinned {
                    t!("launcher.unpin_query")
                } else {
                    t!("launcher.pin_query")
                };
                commands.push((5, label.into_owned(), Icon::Pin, pinned));
            }
        }
        commands
    }

    pub(super) fn dismiss_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(point) = self.menu.take() {
            let commands = self.menu_commands(cx);
            crate::motion::Leaving::start(
                self,
                (point, commands),
                |this| &mut this.menu_closing,
                cx,
            );
        }
    }

    fn context_menu_panel(
        &self,
        commands: Vec<(usize, String, Icon, bool)>,
        width: Pixels,
        interactive: bool,
        cx: &Context<Self>,
    ) -> gpui::Div {
        div()
            .w(width)
            .py(self.px(4.))
            .map(|d| theme::frosted_surface(d, theme::r_8(), theme::elev_menu(), true))
            .when(interactive, |d| {
                d.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            })
            .children(commands.into_iter().map(|(command, label, icon, accent)| {
                div()
                    .id(("launcher-menu", command))
                    .debug_selector(move || format!("launcher-menu-{command}"))
                    .h(self.px(30.))
                    .mx(self.px(4.))
                    .px(self.px(8.))
                    .rounded(theme::r_4())
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .hover(|d| d.bg(theme::wash()))
                    .gap(self.px(8.))
                    .child(
                        svg()
                            .path(icon.path())
                            .size(self.px(16.))
                            .flex_none()
                            .text_color(if accent {
                                theme::signal()
                            } else {
                                theme::text_muted()
                            }),
                    )
                    .child(div().min_w_0().flex_1().truncate().child(label))
                    .when(interactive, |d| {
                        d.on_click(cx.listener(move |this, _, w, cx| {
                            this.menu_action(command, w, cx);
                        }))
                    })
            }))
    }

    fn context_menu(
        &self,
        point: Point<Pixels>,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let commands = self.menu_commands(cx);
        let width = self.px(216.);
        let height = self.px(30. * commands.len() as f32 + 8.);
        let viewport = window.viewport_size();
        let panel = crate::motion::appear(
            self.context_menu_panel(commands, width, true, cx),
            ("launcher-menu-appear", self.menu_serial),
            0.,
            -crate::motion::NUDGE,
        );
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.dismiss_menu(cx)),
            )
            .child(
                div()
                    .absolute()
                    .left(point.x.min(viewport.width - width).max(gpui::px(0.)))
                    .top(point.y.min(viewport.height - height).max(gpui::px(0.)))
                    .child(panel),
            )
            .into_any_element()
    }

    fn context_menu_closing(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let ghost = self.menu_closing.as_ref()?;
        let (point, commands) = ghost.value.clone();
        let width = self.px(216.);
        let height = self.px(30. * commands.len() as f32 + 8.);
        let viewport = window.viewport_size();
        let panel = crate::motion::leave(
            self.context_menu_panel(commands, width, false, cx),
            ghost.id("launcher-menu-leave"),
            0.,
            -crate::motion::NUDGE,
        );
        Some(
            div()
                .absolute()
                .left(point.x.min(viewport.width - width).max(gpui::px(0.)))
                .top(point.y.min(viewport.height - height).max(gpui::px(0.)))
                .child(panel)
                .into_any_element(),
        )
    }
    fn toggle_selected_query_pin(&mut self, key: &str, cx: &mut Context<Self>) {
        let query = self.input.read(cx).committed_text().trim().to_owned();
        if query.is_empty() {
            return;
        }
        SettingsStore::global(cx).update(cx, |store, cx| {
            store.update(
                |s| {
                    s.toggle_launcher_query_pin(&query, key);
                },
                cx,
            );
        });
        self.merge(cx);
        self.scroll
            .scroll_to_item(self.selected, gpui::ScrollStrategy::Nearest);
    }
    pub(super) fn menu_action(
        &mut self,
        command: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        let Some(row) = self.rows.get(self.selected) else {
            return;
        };
        match (command, &row.target) {
            (5, _) => {
                if let Some(key) = row.target.pin_key() {
                    self.toggle_selected_query_pin(&key, cx);
                }
            }
            (4, _) => {
                if let Some(rule) = row.exclusion() {
                    filters::exclude(rule, cx);
                }
            }
            (1, Target::App(id)) => {
                let id = id.clone();
                self.close(window);
                crate::explorer::spawn_thread("launcher-elevate", move || {
                    if let Err(error) = platform::run_as_admin(&id) {
                        log::warn!("Launcher elevation: {error}");
                        platform::show_error(&format!("{}\n{error}", t!("launcher.failed")));
                    }
                });
            }
            (2, Target::App(id)) => {
                if let Some(path) = self.catalog.read(cx).locations.get(id).cloned() {
                    if SettingsStore::global(cx)
                        .read(cx)
                        .settings
                        .open_folders_in_iris
                        && let Some(services) =
                            cx.try_global::<LauncherServices>().map(|s| s.0.clone())
                        && let (Some(dir), Some(name)) = (path.parent(), path.file_name())
                    {
                        let target = iris_core::takeover::Target::Folder(dir.to_owned());
                        let select = vec![name.to_string_lossy().into_owned()];
                        self.close(window);
                        cx.defer(move |cx| {
                            crate::open_target(cx, &services, target, &select, None);
                        });
                        return;
                    }
                    let shell = Arc::clone(&self.shell);
                    self.close(window);
                    crate::explorer::spawn_thread("launcher-reveal", move || {
                        if let Err(e) = shell.reveal_in_explorer(&path, true) {
                            log::warn!("Launcher reveal: {e}");
                        }
                    });
                }
            }
            (2, Target::File(p)) => {
                let path = p.clone();
                if SettingsStore::global(cx)
                    .read(cx)
                    .settings
                    .open_folders_in_iris
                    && let Some(services) = cx.try_global::<LauncherServices>().map(|s| s.0.clone())
                    && let (Some(dir), Some(name)) = (path.parent(), path.file_name())
                {
                    let target = iris_core::takeover::Target::Folder(dir.to_owned());
                    let select = vec![name.to_string_lossy().into_owned()];
                    self.close(window);
                    cx.defer(move |cx| {
                        crate::open_target(cx, &services, target, &select, None);
                    });
                    return;
                }
                let shell = Arc::clone(&self.shell);
                self.close(window);
                crate::explorer::spawn_thread("launcher-reveal", move || {
                    if let Err(e) = shell.reveal_in_explorer(&path, true) {
                        log::warn!("Launcher reveal: {e}");
                    }
                });
            }
            (3, Target::File(p)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(p.display().to_string()));
            }
            _ => self.choose(window, cx),
        }
        cx.notify();
    }
}

impl Launcher {
    fn quick_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if !self.format_bar.is_open()
            && mods.alt
            && !mods.control
            && !mods.shift
            && !mods.platform
            && let Some(n) = key
                .key
                .parse::<usize>()
                .ok()
                .map(|digit| if digit == 0 { 10 } else { digit })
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
            .h(self.px(SEARCH_HEIGHT))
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
        if !self.status.is_empty() {
            self.status.clone()
        } else if !self.prefs.apps
            && !self.prefs.files
            && !self.prefs.settings
            && !self.prefs.actions
        {
            t!("launcher.empty").into_owned()
        } else {
            t!("palette.no_match").into_owned()
        }
    }
}
impl Render for Launcher {
    #[expect(
        clippy::too_many_lines,
        reason = "keeps the layout and its interaction handlers together"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty =
            self.input.read(cx).committed_text().trim().is_empty() && !self.formats_active();
        let show_formats = !empty && self.supports_formats();
        self.geometry(empty, show_formats, window, cx);
        if !self.rows.is_empty() && self.visuals.is_none() {
            self.visuals = visuals::Visuals::new(cx);
        }
        if let Some(v) = &self.visuals {
            v.drawing(window, cx);
        }
        if self.prefs.clock_format != 0 && self.clock.is_none() {
            let mode = self.prefs.clock_format;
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
            .bg(theme::menu_bg())
            .text_color(theme::text())
            .text_size(self.px(14.))
            .id("iris-launcher")
            .a11y(gpui::Role::Dialog, t!("launcher.title"))
            .a11y_announce(|| self.rows.get(self.selected).map(|r| r.label.clone()))
            .key_context("IrisLauncher")
            .on_key_down(cx.listener(Self::quick_key))
            .on_mouse_move(
                cx.listener(|this, event: &gpui::MouseMoveEvent, window, _| {
                    this.record_pointer(event.position, window);
                }),
            )
            .on_action(cx.listener(|this, _: &Previous, _, cx| {
                this.select(this.selected.saturating_sub(1), cx);
            }))
            .on_action(cx.listener(|this, _: &Next, _, cx| {
                this.select(
                    (this.selected + 1).min(this.rows.len().saturating_sub(1)),
                    cx,
                );
            }))
            .child(self.search_bar(empty || show_formats))
            .when(show_formats, |d| {
                d.child(
                    div()
                        .flex_none()
                        .h(self.px(FORMATS_HEIGHT))
                        .px(self.px(16.))
                        .border_b_1()
                        .border_color(theme::line())
                        .child(crate::motion::appear_in_place(
                            crate::search_formats::row(
                                "launcher-file-formats",
                                &self.format_bar,
                                &crate::search_formats::recommended(cx),
                                &self.formats,
                                cx,
                                Self::change_formats,
                            ),
                            "launcher-formats-appear",
                        )),
                )
            });
        if !empty && !self.rows.is_empty() {
            let list = uniform_list(
                "launcher-list",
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
            let body = crate::motion::appear(
                div()
                    .flex()
                    .size_full()
                    .min_h_0()
                    .child(results)
                    .when(self.prefs.preview, |d| d.child(self.preview(window, cx))),
                "launcher-results-appear",
                0.,
                -crate::motion::NUDGE,
            );
            root = root.child(div().flex_1().min_h_0().w_full().child(body));
            if let Some(point) = self.menu {
                root = root.child(self.context_menu(point, window, cx));
            } else if let Some(closing) = self.context_menu_closing(window, cx) {
                root = root.child(closing);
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
            .child(root)
            .children(self.confirm_overlay(window, cx))
    }
}
