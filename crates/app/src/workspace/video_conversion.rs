use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    Context, Entity, FocusHandle, Focusable, Modifiers, MouseButton, Window, anchored, deferred,
    div, point, prelude::*, px, svg,
};
use rust_i18n::t;

use super::Workspace;
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::components::{
    Button, ButtonSize, ButtonVariant, Checkbox, Dialog, DialogSlot, DialogWidth, Dropdown,
    DropdownChevron, IconButton,
};
use crate::keynav::KeyStop as _;
use crate::shell::Shell;
use crate::text_input::TextInput;
use crate::theme::{self, UiFont as _};
use crate::video_conversion::{
    self as worker, BatchInput, Event, MediaInfo, Options, Preset, Quality, Resolution,
};

struct Item {
    id: usize,
    input: BatchInput,
    inspected: bool,
    media: Option<MediaInfo>,
    result: Option<Result<PathBuf, String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenMenu {
    Quality,
    Resolution,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MenuChoice {
    Quality(Quality),
    Resolution(Resolution),
}

#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "tracks independently edited fields"
)]
struct DraftEdits {
    preset: bool,
    resolution: bool,
    quality: bool,
    tracks: bool,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent window and job states can coexist"
)]
pub(super) struct Conversion {
    shell: Arc<dyn Shell>,
    focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    dialog: DialogSlot<()>,
    badge: bool,
    items: Vec<Item>,
    next_id: usize,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    output_name: Entity<TextInput>,
    options: Options,
    edits: DraftEdits,
    destination: Option<PathBuf>,
    destination_changed: bool,
    cancel: Option<Arc<AtomicBool>>,
    current: Option<usize>,
    progress: Option<f32>,
    inspecting: Option<Arc<AtomicBool>>,
    open_menu: Option<OpenMenu>,
    error: Option<String>,
    cancelled: bool,
    picking: bool,
}

impl Drop for Conversion {
    fn drop(&mut self) {
        self.cancel();
        if let Some(cancel) = &self.inspecting {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Workspace {
    pub(super) fn show_video_conversion(
        &mut self,
        files: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = &self.video_conversion
            && panel.read(cx).cancel.is_some()
        {
            panel.update(cx, |panel, cx| panel.show(window, cx));
            return;
        }
        if files.is_empty()
            || files.iter().any(|file| !worker::is_video(file))
            || !crate::extensions::video_tools::enabled()
        {
            return;
        }
        self.dismiss_sidebar_peek(cx);
        let shell = Arc::clone(&self.services.shell);
        let panel = cx.new(|cx| {
            let output_name = cx.new(|cx| {
                TextInput::new(t!("video_convert.output_name").into_owned(), cx).key_stop()
            });
            cx.observe(&output_name, |_, _, cx| cx.notify()).detach();
            let mut panel = Conversion {
                shell,
                focus: cx.focus_handle(),
                previous_focus: None,
                dialog: DialogSlot::new(),
                badge: false,
                items: Vec::new(),
                next_id: 0,
                selected: BTreeSet::new(),
                anchor: None,
                output_name,
                options: Options::default(),
                edits: DraftEdits::default(),
                destination: None,
                destination_changed: false,
                cancel: None,
                current: None,
                progress: None,
                inspecting: None,
                open_menu: None,
                error: None,
                cancelled: false,
                picking: false,
            };
            panel.add_files(files.iter().cloned(), cx);
            panel.show(window, cx);
            panel
        });
        cx.observe(&panel, |_, _, cx| cx.notify()).detach();
        self.video_conversion = Some(panel);
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn set_video_conversion_progress_for_test(&self, cx: &mut Context<Self>) {
        self.video_conversion
            .as_ref()
            .unwrap()
            .update(cx, |panel, cx| {
                panel.cancel = Some(Arc::new(AtomicBool::new(false)));
                panel.apply_event(Event::Started(0), cx);
                panel.apply_event(Event::Progress(0.6), cx);
            });
    }

    #[cfg(test)]
    pub(crate) fn set_video_conversion_media_for_test(&self, cx: &mut Context<Self>) {
        self.video_conversion
            .as_ref()
            .unwrap()
            .update(cx, |panel, cx| {
                panel.items[0].media = Some(MediaInfo {
                    width: Some(1920),
                    height: Some(1080),
                    codec: Some("h264".to_owned()),
                    audio: 1,
                    subtitles: 0,
                });
                cx.notify();
            });
    }

    #[cfg(test)]
    pub(crate) fn video_conversion_inputs_for_test(&self, cx: &gpui::App) -> Vec<BatchInput> {
        self.video_conversion
            .as_ref()
            .unwrap()
            .read(cx)
            .items
            .iter()
            .map(|item| item.input.clone())
            .collect()
    }
}

impl Conversion {
    pub(super) fn has_dialog(&self) -> bool {
        self.dialog.is_open() || self.dialog.is_dismissing()
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dialog.is_open() {
            self.previous_focus = window.focused(cx);
            self.dialog.show(());
            self.badge = false;
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dialog.is_open() {
            return;
        }
        self.badge = self.cancel.is_some();
        self.open_menu = None;
        let previous_focus = self.previous_focus.take();
        DialogSlot::dismiss(
            self,
            |this| &mut this.dialog,
            previous_focus.as_ref().map(|focus| (focus, window)),
            cx,
        );
    }

    fn add_files(&mut self, files: impl IntoIterator<Item = PathBuf>, cx: &mut Context<Self>) {
        let previous_count = self.items.len();
        let mut known: HashSet<_> = self
            .items
            .iter()
            .map(|item| iris_core::path::key(&item.input.source))
            .collect();
        let mut skipped = false;
        for source in files {
            if !worker::is_video(&source) {
                skipped = true;
                continue;
            }
            if !known.insert(iris_core::path::key(&source)) {
                continue;
            }
            self.items.push(Item {
                id: self.next_id,
                input: BatchInput {
                    source,
                    ..BatchInput::default()
                },
                inspected: false,
                media: None,
                result: None,
            });
            self.next_id += 1;
        }
        if self.items.len() > previous_count {
            self.progress = None;
            self.cancelled = false;
            if self.selected.is_empty() {
                self.selected
                    .extend(self.items[previous_count..].iter().map(|item| item.id));
                self.anchor = self.selected.first().copied();
                self.load_selection(cx);
            }
        }
        self.error = skipped.then(|| t!("video_convert.unsupported_selection").into_owned());
        self.inspect_pending(cx);
    }

    fn inspect_pending(&mut self, cx: &mut Context<Self>) {
        if self.inspecting.is_some() {
            return;
        }
        let inputs: Vec<_> = self
            .items
            .iter_mut()
            .filter_map(|item| {
                if item.inspected {
                    return None;
                }
                item.inspected = true;
                Some((item.id, item.input.source.clone()))
            })
            .collect();
        if inputs.is_empty() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.inspecting = Some(Arc::clone(&cancel));
        let (sender, results) = flume::unbounded();
        crate::explorer::spawn_thread("video-inspect", move || {
            worker::inspect(inputs, &cancel, &sender);
        });
        cx.spawn(async move |this, cx| {
            while let Ok((id, media)) = results.recv_async().await {
                if this
                    .update(cx, |this, cx| {
                        if let Some(item) = this.items.iter_mut().find(|item| item.id == id) {
                            item.media = Some(media);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.inspecting = None;
                this.inspect_pending(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking || self.cancel.is_some() {
            return;
        }
        self.picking = true;
        let choice = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t!("video_convert.add_files").into_owned().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = choice.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.picking = false;
                if let Ok(Ok(Some(files))) = result {
                    this.add_files(files, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn choose_destination(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking || self.cancel.is_some() {
            return;
        }
        self.picking = true;
        let choice = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t!("video_convert.output_folder").into_owned().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = choice.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.picking = false;
                if let Ok(Ok(Some(paths))) = result
                    && let Some(folder) = paths.into_iter().next()
                {
                    this.destination = Some(folder);
                    this.destination_changed = true;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn select(&mut self, id: usize, modifiers: Modifiers, cx: &mut Context<Self>) {
        if self.picking || self.cancel.is_some() {
            return;
        }
        if modifiers.shift {
            let anchor = self.anchor.unwrap_or(id);
            if !modifiers.control {
                self.selected.clear();
            }
            self.selected.extend(
                self.items
                    .iter()
                    .map(|item| item.id)
                    .filter(|item| (anchor.min(id)..=anchor.max(id)).contains(item)),
            );
        } else {
            self.anchor = Some(id);
            if !modifiers.control {
                if self.selected.len() == 1 && self.selected.contains(&id) {
                    return;
                }
                self.selected.clear();
                self.selected.insert(id);
            } else if !self.selected.remove(&id) {
                self.selected.insert(id);
            }
        }
        self.load_selection(cx);
    }

    fn load_selection(&mut self, cx: &mut Context<Self>) {
        self.open_menu = None;
        self.error = None;
        let input = self
            .items
            .iter()
            .find(|item| self.selected.contains(&item.id))
            .map(|item| &item.input);
        self.options = input.map_or_else(Options::default, |input| input.options);
        self.edits = DraftEdits::default();
        self.destination = input.and_then(|input| input.destination.clone());
        self.destination_changed = false;
        let name = input
            .filter(|_| self.selected.len() == 1)
            .map_or_else(String::new, |input| {
                input.name.clone().unwrap_or_else(|| {
                    input
                        .source
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                })
            });
        self.output_name
            .update(cx, |field, cx| field.set_text(name, cx));
        cx.notify();
    }

    fn remove_selected(&mut self, cx: &mut Context<Self>) {
        if self.picking || self.cancel.is_some() || self.selected.is_empty() {
            return;
        }
        let first = self.selected.first().copied().unwrap_or_default();
        self.items.retain(|item| !self.selected.contains(&item.id));
        self.anchor = self
            .items
            .iter()
            .find(|item| item.id > first)
            .or_else(|| self.items.last())
            .map(|item| item.id);
        self.selected = self.anchor.into_iter().collect();
        self.progress = None;
        self.load_selection(cx);
    }

    fn pending_settings<'a>(
        &'a self,
        cx: &'a gpui::App,
    ) -> impl Iterator<Item = (usize, BatchInput)> + 'a {
        let single = self.selected.len() == 1;
        let text = self.output_name.read(cx).text();
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| self.selected.contains(&item.id))
            .filter_map(move |(index, item)| {
                let mut input = item.input.clone();
                if self.edits.preset {
                    input.options.preset = self.options.preset;
                }
                if input.options.preset.transcodes() {
                    if self.edits.resolution {
                        input.options.resolution = match self.options.resolution {
                            Resolution::Limit(limit)
                                if item
                                    .media
                                    .as_ref()
                                    .and_then(MediaInfo::short_edge)
                                    .is_some_and(|edge| edge < limit) =>
                            {
                                Resolution::Original
                            }
                            value => value,
                        };
                    }
                    if self.edits.quality {
                        input.options.quality = self.options.quality;
                    }
                    if input.options.preset != item.input.options.preset || self.edits.quality {
                        input.options.quality =
                            supported_quality(input.options.preset, input.options.quality);
                    }
                    if self.edits.tracks {
                        input.options.discard_extra_tracks = self.options.discard_extra_tracks;
                    }
                }
                if self.destination_changed {
                    input.destination.clone_from(&self.destination);
                }
                if single {
                    let stem = input
                        .source
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy();
                    input.name = (!text.is_empty() && text != stem).then(|| text.to_owned());
                }
                (input != item.input).then_some((index, input))
            })
    }

    fn confirm_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking || self.cancel.is_some() {
            return;
        }
        let updates: Vec<_> = self.pending_settings(cx).collect();
        if updates.is_empty() {
            return;
        }
        let single = self.selected.len() == 1;
        for (_, input) in &updates {
            if let Some(name) = &input.name
                && let Err(error) = worker::validate_output_name(name, input.options.preset)
            {
                self.error = Some(
                    t!(
                        "video_convert.bad_output_name",
                        name = name,
                        error = error.to_string()
                    )
                    .into_owned(),
                );
                if single {
                    window.focus(&self.output_name.focus_handle(cx), cx);
                }
                cx.notify();
                return;
            }
        }
        for (index, input) in updates {
            let item = &mut self.items[index];
            item.input = input;
            item.result = None;
        }
        self.progress = None;
        if single {
            self.load_selection(cx);
        } else {
            self.open_menu = None;
            self.edits = DraftEdits::default();
            self.destination_changed = false;
            self.error = None;
            cx.notify();
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.items.is_empty()
            || self.cancel.is_some()
            || self.picking
            || self.inspecting.is_some()
        {
            return;
        }
        let inputs = self.items.iter().map(|item| item.input.clone()).collect();
        for item in &mut self.items {
            item.result = None;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(Arc::clone(&cancel));
        self.progress = Some(0.);
        self.open_menu = None;
        self.error = None;
        self.cancelled = false;
        let (send, receiver) = flume::unbounded();
        crate::explorer::spawn_thread("video-conversion", move || {
            worker::run(inputs, &cancel, &send);
        });
        cx.spawn(async move |this, cx| {
            while let Ok(event) = receiver.recv_async().await {
                if this
                    .update(cx, |this, cx| this.apply_event(event, cx))
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if this.cancel.take().is_some() {
                    this.current = None;
                    this.error = Some(t!("video_convert.stopped").into_owned());
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Started(index) => {
                self.current = Some(index);
            }
            Event::Probed(index, info) => self.items[index].media = Some(info),
            Event::Progress(value) => {
                if let Some(index) = self.current {
                    self.progress = Some(
                        self.progress
                            .unwrap_or_default()
                            .max((index as f32 + value) / self.items.len() as f32),
                    );
                }
            }
            Event::Completed(index, result) => {
                self.items[index].result = Some(result);
                self.progress = Some((index + 1) as f32 / self.items.len() as f32);
            }
            Event::Failed(error) => self.error = Some(error),
            Event::Finished { cancelled } => {
                self.cancel = None;
                self.current = None;
                self.cancelled = cancelled;
            }
        }
        cx.notify();
    }

    fn cancel(&self) {
        if let Some(flag) = &self.cancel {
            flag.store(true, Ordering::Relaxed);
        }
    }

    fn status(&self) -> String {
        if self
            .cancel
            .as_ref()
            .is_some_and(|cancel| cancel.load(Ordering::Relaxed))
        {
            return t!("video_convert.cancelling").into_owned();
        }
        if self.cancel.is_some() {
            let Some(current) = self.current else {
                return t!("video_convert.preparing_tools").into_owned();
            };
            let mut message = t!(
                "video_convert.working",
                current = current + 1,
                total = self.items.len()
            )
            .into_owned();
            if let Some(progress) = self.progress {
                use std::fmt::Write as _;
                let _ = write!(message, " · {:.0}%", (progress * 100.).floor());
            }
            return message;
        }
        if self.cancelled {
            return t!("video_convert.cancelled").into_owned();
        }
        let done = self
            .items
            .iter()
            .filter(|item| matches!(item.result, Some(Ok(_))))
            .count();
        let failed = self
            .items
            .iter()
            .filter(|item| matches!(item.result, Some(Err(_))))
            .count();
        if done + failed > 0 {
            return t!("video_convert.summary", done = done, failed = failed).into_owned();
        }
        t!("video_convert.selection", count = self.items.len()).into_owned()
    }

    #[expect(clippy::too_many_lines, reason = "keeps the output controls together")]
    fn options(
        &self,
        running: bool,
        wide: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let disabled = self.picking || running;
        let can_confirm = !disabled && self.pending_settings(cx).next().is_some();
        let count = self.selected.len();
        let can_reset_destination = self.destination.is_some()
            || (count > 1
                && self.items.iter().any(|item| {
                    self.selected.contains(&item.id) && item.input.destination.is_some()
                }));
        let button = |id, label| {
            Button::new(id, label)
                .size(ButtonSize::Small)
                .key_stop()
                .disabled(disabled)
        };
        let fields = div()
            .id("video-output-fields")
            .when(wide, |d| d.flex_1().min_h_0().overflow_y_scroll())
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(theme::s_8())
                    .child(section_title(t!("video_convert.presets").into_owned()))
                    .child(
                        div()
                            .text_color(theme::text_muted())
                            .text_size(theme::fs_12())
                            .child(t!("video_convert.selected_count", count = count).into_owned()),
                    ),
            )
            .when(count == 0, |d| {
                d.child(
                    div()
                        .text_color(theme::text_muted())
                        .child(t!("video_convert.select_files").into_owned()),
                )
            })
            .when(count != 0, |d| {
                d.child(self.preset_cards(disabled, cx))
                    .when(self.options.preset.transcodes(), |d| {
                        d.child(self.resolution_options(disabled, window, cx))
                            .child(self.quality_options(disabled, window, cx))
                            .child(picks(
                                "video-tracks",
                                "video_convert.tracks",
                                [
                                    (false, "video_convert.keep_tracks"),
                                    (true, "video_convert.allow_drop"),
                                ]
                                .map(|(value, label)| (value, t!(label).into_owned())),
                                self.options.discard_extra_tracks,
                                disabled,
                                |draft, value| {
                                    draft.options.discard_extra_tracks = value;
                                    draft.edits.tracks = true;
                                },
                                cx,
                            ))
                    })
                    .when(count == 1 && !running, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(theme::s_8())
                                .child(section_title(t!("video_convert.output_name").into_owned()))
                                .child(
                                    crate::components::field_frame(
                                        self.output_name.focus_handle(cx).is_focused(window),
                                    )
                                    .debug_selector(|| "video-output-name".to_owned())
                                    .min_w_0()
                                    .flex_1()
                                    .child(self.output_name.clone()),
                                )
                                .child(
                                    div()
                                        .text_color(theme::text_muted())
                                        .child(format!(".{}", self.options.preset.extension())),
                                ),
                        )
                    })
                    .child(setting_path(
                        t!("video_convert.destination").into_owned(),
                        self.destination.as_deref(),
                        t!("video_convert.beside_source").into_owned(),
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(theme::s_4())
                            .when(can_reset_destination, |d| {
                                d.child(
                                    button(
                                        "video-default-output",
                                        t!("video_convert.reset").into_owned(),
                                    )
                                    .variant(ButtonVariant::Quiet)
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.destination = None;
                                            this.destination_changed = true;
                                            cx.notify();
                                        },
                                    )),
                                )
                            })
                            .child(
                                button(
                                    "video-pick-output",
                                    t!("video_convert.browse").into_owned(),
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.choose_destination(window, cx),
                                )),
                            ),
                    ))
            });
        div()
            .debug_selector(|| "video-output-options".to_owned())
            .min_w_0()
            .min_h_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .child(fields)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(theme::s_8())
                    .child(
                        div()
                            .debug_selector(|| "video-tools-status".to_owned())
                            .text_size(theme::fs_12())
                            .text_color(theme::text_muted())
                            .child(crate::extensions::video_tools::status()),
                    )
                    .when(count != 0, |d| {
                        d.child(
                            button(
                                "video-confirm-settings",
                                t!("video_convert.confirm").into_owned(),
                            )
                            .variant(if can_confirm {
                                ButtonVariant::Primary
                            } else {
                                ButtonVariant::Standard
                            })
                            .disabled(!can_confirm)
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.confirm_settings(window, cx);
                                },
                            )),
                        )
                    }),
            )
    }

    fn selected_edges(&self) -> impl Iterator<Item = u32> + '_ {
        self.items
            .iter()
            .filter(|item| self.selected.contains(&item.id))
            .filter_map(|item| item.media.as_ref()?.short_edge())
    }

    fn resolution_options(
        &self,
        disabled: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let resolution = self.options.resolution;
        let more = t!("video_convert.more_resolutions").into_owned();
        let more_label = match resolution {
            Resolution::Original => more,
            Resolution::Limit(edge) => format!("{more} · {edge}p"),
        };
        let has_tiers = Resolution::limits(self.selected_edges()).next().is_some();
        let retain_smaller = matches!(resolution, Resolution::Limit(limit)
            if self.selected_edges().any(|edge| edge < limit));
        div()
            .debug_selector(|| "video-resolution".to_owned())
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(theme::s_4())
                    .child(control_label("video_convert.resolution"))
                    .child(
                        Button::new(
                            "video-resolution-original",
                            resolution_label(Resolution::Original),
                        )
                        .key_stop()
                        .disabled(disabled)
                        .variant(if resolution == Resolution::Original {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Standard
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.options.resolution = Resolution::Original;
                            this.edits.resolution = true;
                            cx.notify();
                        })),
                    )
                    .child(
                        self.menu_trigger(
                            Button::new("video-resolution-more", more_label)
                                .disabled(disabled || !has_tiers)
                                .variant(if resolution == Resolution::Original {
                                    ButtonVariant::Standard
                                } else {
                                    ButtonVariant::Primary
                                }),
                            OpenMenu::Resolution,
                            window,
                            cx,
                        ),
                    ),
            )
            .when(self.inspecting.is_some() || retain_smaller, |d| {
                let label = if self.inspecting.is_some() {
                    t!("video_convert.inspecting")
                } else {
                    t!("video_convert.retain_smaller")
                };
                d.child(
                    div()
                        .pt(theme::s_4())
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        .child(label.into_owned()),
                )
            })
    }

    fn quality_options(
        &self,
        disabled: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let current = supported_quality(self.options.preset, self.options.quality);
        let advanced = matches!(
            current,
            Quality::Crf(_) | Quality::Bitrate(_) | Quality::Lossless
        );
        let label = if advanced {
            quality_label(current)
        } else {
            t!("video_convert.advanced").into_owned()
        };
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(theme::s_4())
            .child(picks(
                "video-quality",
                "video_convert.quality",
                [Quality::High, Quality::Balanced, Quality::Small]
                    .map(|value| (value, quality_label(value))),
                current,
                disabled,
                |draft, value| {
                    draft.options.quality = value;
                    draft.edits.quality = true;
                },
                cx,
            ))
            .child(
                self.menu_trigger(
                    Button::new("video-quality-advanced", label)
                        .disabled(disabled)
                        .variant(if advanced {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Standard
                        }),
                    OpenMenu::Quality,
                    window,
                    cx,
                ),
            )
    }

    fn menu_trigger(
        &self,
        button: Button,
        menu: OpenMenu,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let open = self.open_menu == Some(menu);
        let toggle = button
            .key_stop()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_menu = (this.open_menu != Some(menu)).then_some(menu);
                cx.notify();
            }))
            .into_div()
            .child(DropdownChevron(open));
        div().relative().flex_none().child(toggle).when(open, |d| {
            let viewport = window.viewport_size();
            d.child(
                deferred(
                    anchored().position(point(px(0.), px(0.))).child(
                        div()
                            .id("video-options-scrim")
                            .w(viewport.width)
                            .h(viewport.height)
                            .occlude()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.open_menu = None;
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            ),
                    ),
                )
                .with_priority(6),
            )
            .child(
                div().absolute().top_full().left_0().child(
                    deferred(
                        anchored()
                            .snap_to_window_with_margin(theme::s_8())
                            .child(self.option_menu(menu, window, cx)),
                    )
                    .with_priority(7),
                ),
            )
        })
    }

    fn option_menu(&self, menu: OpenMenu, window: &Window, cx: &Context<Self>) -> Dropdown {
        let (label, selector, values, current): (_, _, Vec<_>, _) = match menu {
            OpenMenu::Quality => (
                "video_convert.advanced",
                "video-quality-choice",
                Quality::advanced(self.options.preset)
                    .map(MenuChoice::Quality)
                    .collect(),
                MenuChoice::Quality(supported_quality(self.options.preset, self.options.quality)),
            ),
            OpenMenu::Resolution => (
                "video_convert.resolution",
                "video-resolution-choice",
                Resolution::limits(self.selected_edges())
                    .map(Resolution::Limit)
                    .map(MenuChoice::Resolution)
                    .collect(),
                MenuChoice::Resolution(self.options.resolution),
            ),
        };
        let count = values.len();
        values.into_iter().enumerate().fold(
            Dropdown::new(selector, count)
                .label(t!(label).into_owned())
                .in_window()
                .scrolls(true)
                .w(theme::scaled_px(if menu == OpenMenu::Quality {
                    250.
                } else {
                    150.
                }))
                .max_h((window.viewport_size().height * 0.55).min(theme::scaled_px(280.))),
            |list, (index, value)| {
                let selected = value == current;
                let label = match value {
                    MenuChoice::Quality(quality) => quality_label(quality),
                    MenuChoice::Resolution(resolution) => resolution_label(resolution),
                };
                list.child(
                    div()
                        .id((selector, index))
                        .debug_selector(|| format!("{selector}-{index}"))
                        .key_stop()
                        .cursor_pointer()
                        .a11y(gpui::Role::ListBoxOption, label.clone())
                        .aria_selected(selected)
                        .h(theme::h_ctl_md())
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .px(theme::s_8())
                        .rounded(theme::r_8())
                        .when(selected, |d| d.bg(theme::signal_wash()))
                        .hover(|style| style.bg(theme::wash()))
                        .child(
                            svg()
                                .path(Icon::Check.path())
                                .size(theme::s_16())
                                .text_color(if selected {
                                    theme::signal()
                                } else {
                                    theme::clear()
                                }),
                        )
                        .child(label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            match value {
                                MenuChoice::Quality(quality) => {
                                    this.options.quality = quality;
                                    this.edits.quality = true;
                                }
                                MenuChoice::Resolution(resolution) => {
                                    this.options.resolution = resolution;
                                    this.edits.resolution = true;
                                }
                            }
                            this.open_menu = None;
                            window.focus(&this.focus, cx);
                            cx.notify();
                        })),
                )
            },
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps the output preset definitions with the cards"
    )]
    fn preset_cards(&self, running: bool, cx: &Context<Self>) -> impl IntoElement {
        let card = |(preset, name, description): (Preset, &str, &str)| {
            let selected = self.options.preset == preset;
            let check = selected.then_some(Icon::Check);
            div()
                .id(("video-preset", preset as usize))
                .debug_selector(|| format!("video-preset-{}", preset as usize))
                .a11y(gpui::Role::ListBoxOption, format!("{name} · {description}"))
                .aria_selected(selected)
                .when(!running, |d| {
                    d.key_stop()
                        .cursor_pointer()
                        .hover(move |style| {
                            style.bg(if selected {
                                theme::signal_wash()
                            } else {
                                theme::wash()
                            })
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.options.preset = preset;
                            this.edits.preset = true;
                            this.open_menu = None;
                            cx.notify();
                        }))
                })
                .w_full()
                .p(theme::s_12())
                .rounded(theme::r_8())
                .border_1()
                .border_color(if selected {
                    theme::signal_line()
                } else {
                    theme::line()
                })
                .bg(if selected {
                    theme::signal_wash()
                } else {
                    theme::overlay()
                })
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .justify_between()
                        .items_start()
                        .gap(theme::s_4())
                        .child(
                            div()
                                .min_w_0()
                                .text_left()
                                .child(section_title(name.to_owned()))
                                .child(
                                    div()
                                        .text_size(theme::fs_12())
                                        .text_color(theme::text_muted())
                                        .child(description.to_owned()),
                                ),
                        )
                        .children(check.map(|icon| {
                            svg()
                                .path(icon.path())
                                .size(theme::s_16())
                                .flex_none()
                                .text_color(theme::signal())
                        })),
                )
        };
        div()
            .id("video-presets")
            .a11y(
                gpui::Role::ListBox,
                t!("video_convert.presets").into_owned(),
            )
            .flex()
            .flex_col()
            .gap(theme::s_8())
            .children(
                [
                    [
                        (Preset::Mp4, "MP4", "video_convert.mp4_desc"),
                        (Preset::Webm, "WebM", "video_convert.webm_desc"),
                    ],
                    [
                        (Preset::MkvCopy, "MKV", "video_convert.remux_desc"),
                        (Preset::Mp4Copy, "MP4", "video_convert.remux_desc"),
                    ],
                ]
                .map(|row| {
                    div().flex().gap(theme::s_8()).children(row.map(
                        |(preset, name, description)| {
                            let description = t!(description);
                            div().flex().flex_1().min_w_0().child(card((
                                preset,
                                name,
                                description.as_ref(),
                            )))
                        },
                    ))
                }),
            )
    }

    fn results(&self, wide: bool, cx: &Context<Self>) -> impl IntoElement {
        let disabled = self.picking || self.cancel.is_some();
        div()
            .debug_selector(|| "video-queue".to_owned())
            .when(wide, |d| d.w(theme::scaled_px(352.)).flex_none())
            .min_w_0()
            .flex()
            .flex_col()
            .rounded(theme::r_8())
            .border_1()
            .border_color(theme::line())
            .bg(theme::wash())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(theme::s_4())
                    .p(theme::s_8())
                    .border_b_1()
                    .border_color(theme::line())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::s_8())
                            .child(section_title(t!("video_convert.queue").into_owned()))
                            .child(
                                div()
                                    .text_size(theme::fs_12())
                                    .text_color(theme::text_muted())
                                    .child(
                                        t!("video_convert.selection", count = self.items.len())
                                            .into_owned(),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(theme::s_4())
                            .child(
                                Button::new(
                                    "video-add-files",
                                    t!("video_convert.add_files").into_owned(),
                                )
                                .icon(Icon::Plus)
                                .key_stop()
                                .disabled(disabled)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.pick_files(window, cx)),
                                ),
                            )
                            .child(
                                Button::new(
                                    "video-remove-selected",
                                    t!("video_convert.remove_selected").into_owned(),
                                )
                                .icon(Icon::Trash)
                                .key_stop()
                                .disabled(disabled || self.selected.is_empty())
                                .on_click(cx.listener(|this, _, _, cx| this.remove_selected(cx))),
                            ),
                    ),
            )
            .when(self.items.is_empty(), |d| {
                d.child(
                    div()
                        .p(theme::s_12())
                        .text_color(theme::text_muted())
                        .child(t!("video_convert.queue_empty").into_owned()),
                )
            })
            .child(
                div()
                    .id("video-conversion-files")
                    .a11y(gpui::Role::ListBox, t!("video_convert.queue").into_owned())
                    .when(wide, |d| d.flex_1().min_h_0())
                    .when(!wide, |d| d.max_h(theme::scaled_px(176.)))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(theme::s_4())
                    .p(theme::s_4())
                    .children(
                        self.items
                            .iter()
                            .enumerate()
                            .map(|(index, item)| self.file_row(index, item, disabled, cx)),
                    ),
            )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps queue row layout and interaction together"
    )]
    fn file_row(
        &self,
        index: usize,
        item: &Item,
        disabled: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let id = item.id;
        let panel = cx.weak_entity();
        let source = &item.input.source;
        let filename = source
            .file_name()
            .unwrap_or(source.as_os_str())
            .to_string_lossy();
        let output = item.input.name.as_deref().map_or_else(
            || source.file_stem().unwrap_or_default().to_string_lossy(),
            std::borrow::Cow::Borrowed,
        );
        let preset = item.input.options.preset;
        let format = preset_label(preset);
        let target = format!("{output}.{}", preset.extension());
        let summary = if preset.transcodes() {
            format!(
                "{target} · {} · {}",
                resolution_label(item.input.options.resolution),
                quality_label(item.input.options.quality)
            )
        } else {
            target
        };
        let media = item.media.as_ref();
        let dimensions = media.and_then(|media| media.width.zip(media.height));
        let folder = item
            .input
            .destination
            .as_deref()
            .or_else(|| source.parent());
        let details = [
            Some(source.display().to_string()),
            dimensions.map(|(w, h)| format!("{w} × {h}")),
            media.and_then(|media| media.codec.clone()),
            media.map(|media| {
                t!(
                    "video_convert.track_counts",
                    audio = media.audio,
                    subtitles = media.subtitles
                )
                .into_owned()
            }),
            Some(format!("{format} · {summary}")),
            folder.map(|folder| folder.display().to_string()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
        let selected = self.selected.contains(&id);
        let active = self.current == Some(index);
        let (status, glyph, ink) = match &item.result {
            Some(Ok(_)) => (
                t!("video_convert.file_done").into_owned(),
                Icon::Check,
                theme::signal(),
            ),
            Some(Err(error)) => (error.clone(), Icon::Close, theme::danger()),
            None if active => (
                t!("video_convert.file_running").into_owned(),
                Icon::PlayBadge,
                theme::signal(),
            ),
            None if self.cancelled => (
                t!("video_convert.cancelled").into_owned(),
                Icon::PlayBadge,
                theme::text_muted(),
            ),
            None => (
                t!("video_convert.file_waiting").into_owned(),
                Icon::PlayBadge,
                theme::text_muted(),
            ),
        };
        div()
            .id(("video-queue-row", id))
            .debug_selector(|| format!("video-queue-row-{id}"))
            .a11y(gpui::Role::ListBoxOption, filename.to_string())
            .aria_selected(selected)
            .aria_description(format!("{format} · {summary} · {status}"))
            .h(theme::scaled_px(48.))
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .px(theme::s_8())
            .rounded(theme::r_8())
            .when(selected || active, |d| d.bg(theme::signal_wash()))
            .when(!disabled, |d| {
                d.key_stop()
                    .cursor_pointer()
                    .when(!selected, |d| d.hover(|s| s.bg(theme::wash_strong())))
                    .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                        this.select(id, event.modifiers(), cx);
                    }))
            })
            .child(
                Checkbox::new(("video-queue-check", id), filename.to_string(), selected)
                    .child(div())
                    .gap(gpui::px(0.))
                    .disabled(disabled)
                    .key_stop()
                    .on_toggle(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = panel.update(cx, |this, cx| {
                            this.select(
                                id,
                                Modifiers {
                                    control: true,
                                    ..Modifiers::none()
                                },
                                cx,
                            );
                        });
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(filename.into_owned()))
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::fs_12())
                            .text_color(theme::text_muted())
                            .child(summary),
                    )
                    .id(("video-queue-name", id))
                    .tooltip(crate::workspace::tooltip(details)),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(theme::scaled_px(96.))
                    .truncate()
                    .px(theme::s_4())
                    .py(theme::s_2())
                    .rounded(theme::r_4())
                    .bg(theme::wash_strong())
                    .text_size(theme::fs_12())
                    .child(format),
            )
            .when_some(
                item.result.as_ref().and_then(|result| result.as_ref().ok()),
                |d, path| d.child(self.reveal_button(id, path, cx)),
            )
            .when(
                active
                    || self.cancelled && item.result.is_none()
                    || matches!(item.result, Some(Err(_))),
                |d| {
                    d.child(
                        div()
                            .id(("video-row-status", id))
                            .flex_none()
                            .a11y(gpui::Role::Status, status.clone())
                            .tooltip(crate::workspace::tooltip(status))
                            .child(svg().path(glyph.path()).size(theme::s_16()).text_color(ink)),
                    )
                },
            )
    }

    fn reveal_button(&self, id: usize, path: &Path, cx: &Context<Self>) -> IconButton {
        let shell = Arc::clone(&self.shell);
        let path = path.to_path_buf();
        let label = t!("menu.reveal_in_explorer").into_owned();
        IconButton::new(("video-reveal", id), Icon::Folder, label.clone())
            .key_stop()
            .tooltip(crate::workspace::tooltip(label))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                let shell = Arc::clone(&shell);
                let path = path.clone();
                crate::explorer::spawn_thread("video-reveal", move || {
                    if let Err(error) = shell.reveal_in_explorer(&path, true) {
                        log::warn!("could not reveal converted video: {error}");
                    }
                });
            }))
    }
}

impl Render for Conversion {
    #[expect(
        clippy::too_many_lines,
        reason = "keeps conversion dialog layout and actions together"
    )]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.has_dialog() {
            if !self.badge {
                return div().into_any_element();
            }
            return crate::motion::corner_card(
                div()
                    .ui_font()
                    .text_color(theme::text())
                    .occlude()
                    .rounded(theme::r_12())
                    .bg(theme::overlay())
                    .border_1()
                    .border_color(theme::line())
                    .shadow(theme::elev_float())
                    .p(theme::s_12())
                    .flex()
                    .items_center()
                    .gap(theme::s_8())
                    .child(
                        div()
                            .flex_1()
                            .min_w(theme::scaled_px(185.))
                            .flex()
                            .flex_col()
                            .gap(theme::s_4())
                            .child(t!("video_convert.title").into_owned())
                            .child(div().text_size(theme::fs_12()).child(self.status()))
                            .child(progress_bar(
                                "video-background-progress",
                                self.progress.unwrap_or_default(),
                            )),
                    )
                    .child(
                        Button::new("video-show", t!("video_convert.show").into_owned())
                            .key_stop()
                            .on_click(cx.listener(|this, _, window, cx| this.show(window, cx))),
                    ),
            );
        }

        let running = self.cancel.is_some();
        let weak = cx.weak_entity();
        let dismiss = weak.clone();
        let viewport = window.viewport_size();
        let width = (viewport.width - theme::s_16() * 2.).clamp(px(1.), theme::scaled_px(900.));
        let wide = width >= theme::scaled_px(715.);
        let height = (viewport.height - theme::s_16() * 2.)
            .clamp(px(1.), theme::scaled_px(if wide { 588. } else { 700. }));
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(theme::s_8())
            .child(
                Button::new(
                    "video-close",
                    t!(if running {
                        "video_convert.background"
                    } else {
                        "props.close"
                    })
                    .into_owned(),
                )
                .size(ButtonSize::Regular)
                .key_stop()
                .on_click(cx.listener(|this, _, window, cx| this.hide(window, cx))),
            )
            .child(if running {
                Button::new("video-cancel", t!("video_convert.cancel").into_owned())
                    .size(ButtonSize::Regular)
                    .key_stop()
                    .disabled(
                        self.cancel
                            .as_ref()
                            .is_some_and(|cancel| cancel.load(Ordering::Relaxed)),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel();
                        cx.notify();
                    }))
            } else {
                Button::new("video-start", t!("video_convert.start").into_owned())
                    .size(ButtonSize::Regular)
                    .icon(Icon::PlayBadge)
                    .key_stop()
                    .variant(ButtonVariant::Primary)
                    .disabled(self.items.is_empty() || self.picking || self.inspecting.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
            });
        let status = self.status();
        let footer = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .pt(theme::s_12())
            .border_t_1()
            .border_color(theme::line())
            .gap(theme::s_12())
            .child(
                div()
                    .flex_1()
                    .min_w(theme::scaled_px(135.))
                    .flex()
                    .flex_col()
                    .gap(theme::s_8())
                    .child(
                        div()
                            .id("video-conversion-status")
                            .a11y(gpui::Role::Status, status.clone())
                            .text_color(theme::text_muted())
                            .text_size(theme::fs_12())
                            .child(status),
                    )
                    .when_some(self.progress, |d, progress| {
                        d.child(progress_bar("video-dialog-progress", progress))
                    }),
            )
            .child(buttons);
        let body = div()
            .id("video-conversion-content")
            .flex_1()
            .min_h_0()
            .when(!wide, gpui::StatefulInteractiveElement::overflow_y_scroll)
            .flex()
            .flex_col()
            .gap(theme::s_12())
            .children(self.error.clone().map(crate::components::error_line))
            .child(
                div()
                    .flex()
                    .gap(theme::s_16())
                    .when(wide, |d| d.flex_1().min_h_0())
                    .when(!wide, |d| d.flex_none().flex_col())
                    .child(self.results(wide, cx))
                    .child(self.options(running, wide, window, cx)),
            );
        let dialog = Dialog::new("video-conversion", t!("video_convert.title").into_owned())
            .debug_selector(|| "video-conversion-panel".to_owned())
            .width(DialogWidth::Form)
            .w(width)
            .h(height)
            .panel_slide(theme::scaled_px(crate::motion::SLIDE_LG))
            .focus_scope(&self.focus)
            .child(body)
            .buttons(footer)
            .on_cancel(move |window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    if this.open_menu.take().is_some() {
                        window.focus(&this.focus, cx);
                        cx.notify();
                    } else {
                        this.hide(window, cx);
                    }
                });
            })
            .on_dismiss(move |_, window, cx| {
                let _ = dismiss.update(cx, |this, cx| this.hide(window, cx));
            });
        self.dialog
            .render(|(), _| Some(dialog))
            .map_or_else(|| div().into_any_element(), IntoElement::into_any_element)
    }
}

fn progress_bar(id: &'static str, progress: f32) -> impl IntoElement {
    div()
        .id(id)
        .debug_selector(|| id.to_owned())
        .h(theme::s_4())
        .w_full()
        .bg(theme::wash_strong())
        .rounded(theme::R_FULL)
        .child(
            div()
                .debug_selector(|| format!("{id}-fill"))
                .h_full()
                .w(gpui::relative(progress.clamp(0., 1.)))
                .bg(theme::signal())
                .rounded(theme::R_FULL),
        )
}

fn quality_label(quality: Quality) -> String {
    match quality {
        Quality::High => t!("video_convert.high").into_owned(),
        Quality::Balanced => t!("video_convert.balanced").into_owned(),
        Quality::Small => t!("video_convert.small").into_owned(),
        Quality::Crf(value) => t!("video_convert.crf", value = value).into_owned(),
        Quality::Bitrate(value) => t!("video_convert.bitrate", value = value).into_owned(),
        Quality::Lossless => t!("video_convert.lossless").into_owned(),
    }
}

fn supported_quality(preset: Preset, quality: Quality) -> Quality {
    if matches!(quality, Quality::Crf(_) | Quality::Lossless)
        && !Quality::advanced(preset).any(|value| value == quality)
    {
        Quality::Balanced
    } else {
        quality
    }
}

fn resolution_label(resolution: Resolution) -> String {
    match resolution {
        Resolution::Original => t!("video_convert.original").into_owned(),
        Resolution::Limit(edge) => format!("{edge}p"),
    }
}

fn preset_label(preset: Preset) -> String {
    match preset {
        Preset::Mp4 => "MP4 / H.264".into(),
        Preset::Webm => "WebM / VP9".into(),
        Preset::MkvCopy | Preset::Mp4Copy => t!(
            "video_convert.remux_short",
            format = preset.extension().to_ascii_uppercase()
        )
        .into_owned(),
    }
}

fn control_label(key: &'static str) -> impl IntoElement {
    div()
        .w(theme::scaled_px(78.))
        .text_size(theme::fs_12())
        .child(t!(key).into_owned())
}

fn section_title(label: String) -> impl IntoElement {
    div().font_weight(theme::FW_STRONG).child(label)
}

fn setting_path(
    label: String,
    path: Option<&Path>,
    fallback: String,
    actions: impl IntoElement,
) -> impl IntoElement {
    let path = path.map(|path| path.display().to_string());
    div()
        .flex()
        .items_center()
        .gap(theme::s_8())
        .pt(theme::s_8())
        .border_t_1()
        .border_color(theme::line())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(section_title(label.clone()))
                .child(
                    div()
                        .id(label)
                        .truncate()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_muted())
                        .when_some(path.clone(), |d, path| {
                            d.tooltip(crate::workspace::tooltip(path))
                        })
                        .child(path.unwrap_or(fallback)),
                ),
        )
        .child(actions)
}

fn picks<T: Copy + PartialEq + 'static>(
    id: &'static str,
    label: &'static str,
    values: impl IntoIterator<Item = (T, String)>,
    current: T,
    running: bool,
    set: fn(&mut Conversion, T),
    cx: &Context<Conversion>,
) -> impl IntoElement {
    div()
        .debug_selector(|| id.to_owned())
        .flex()
        .flex_wrap()
        .items_center()
        .gap(theme::s_4())
        .child(control_label(label))
        .children(
            values
                .into_iter()
                .enumerate()
                .map(|(index, (value, label))| {
                    Button::new((id, index), label)
                        .key_stop()
                        .disabled(running)
                        .variant(if value == current {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Standard
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            set(this, value);
                            cx.notify();
                        }))
                }),
        )
}
