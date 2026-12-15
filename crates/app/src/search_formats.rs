use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Anchor, AnimationExt as _, AnyElement, App, AppContext as _, Bounds, ClickEvent, Context,
    Entity, Focusable, MouseDownEvent, Pixels, Point, Stateful, Subscription, Window, anchored,
    canvas, deferred, div, point, prelude::*, svg,
};
use iris_core::filetype::{FileKind, kind_for_extension};
use iris_core::index_query::{FileFormat, SoftwareFormat, TypeFilter, split_file_formats};
use rust_i18n::t;

use crate::{
    a11y::A11yExt as _,
    assets::Icon,
    motion,
    settings::SettingsStore,
    text_input::{InputEvent, TextInput},
    theme,
    workspace::TooltipBelowExt as _,
};

mod industry;
pub(crate) use industry::Industry;

const VISIBLE_FORMATS: usize = FileFormat::LIMIT - 1;
const CHIP_WIDTH: f32 = 94.;
pub(crate) const MENU_HEIGHT: f32 = 228.;

pub(crate) fn type_label(kind: TypeFilter) -> Cow<'static, str> {
    match kind {
        TypeFilter::Folder => t!("filter.type_folder"),
        TypeFilter::Document => t!("filter.type_document"),
        TypeFilter::Image => t!("filter.type_image"),
        TypeFilter::Audio => t!("filter.type_audio"),
        TypeFilter::Video => t!("filter.type_video"),
        TypeFilter::Archive => t!("filter.type_archive"),
        TypeFilter::Code => t!("filter.type_code"),
        TypeFilter::Executable => t!("filter.type_app"),
    }
}

fn label(format: &FileFormat) -> String {
    match format {
        FileFormat::Category(kind) => type_label(*kind).into_owned(),
        FileFormat::Software(kind) => software_label(*kind).into_owned(),
        FileFormat::Extension(ext) => format!(".{ext}"),
    }
}

fn software_label(kind: SoftwareFormat) -> Cow<'static, str> {
    match kind {
        SoftwareFormat::WordProcessor => t!("filter.software_word"),
        SoftwareFormat::Spreadsheet => t!("filter.software_sheet"),
        SoftwareFormat::Presentation => t!("filter.software_slides"),
        SoftwareFormat::Pdf => Cow::Borrowed("PDF"),
        SoftwareFormat::CodeEditor => t!("filter.software_code"),
        SoftwareFormat::Notebook => t!("filter.software_notebook"),
        SoftwareFormat::Dataset => t!("filter.software_dataset"),
        SoftwareFormat::RasterEditor => t!("filter.software_raster"),
        SoftwareFormat::VectorEditor => t!("filter.software_vector"),
        SoftwareFormat::Publishing => t!("filter.software_publishing"),
        SoftwareFormat::VideoProject => t!("filter.software_video_project"),
        SoftwareFormat::AudioProject => t!("filter.software_audio_project"),
        SoftwareFormat::VideoMedia => t!("filter.software_video_media"),
        SoftwareFormat::Cad => Cow::Borrowed("CAD"),
        SoftwareFormat::Bim => Cow::Borrowed("BIM"),
        SoftwareFormat::Model3d => t!("filter.software_model"),
        SoftwareFormat::Gis => Cow::Borrowed("GIS"),
    }
}

/// The compact strip has a fixed slot width. Keep the full name for the menu and screen readers.
fn compact_label(format: &FileFormat) -> String {
    match format {
        FileFormat::Category(TypeFilter::Document) => t!("filter.chip_document"),
        FileFormat::Category(TypeFilter::Image) => t!("filter.chip_image"),
        FileFormat::Category(TypeFilter::Archive) => t!("filter.chip_archive"),
        FileFormat::Category(TypeFilter::Executable) => t!("filter.chip_app"),
        FileFormat::Software(SoftwareFormat::WordProcessor) => t!("filter.chip_word"),
        FileFormat::Software(SoftwareFormat::Spreadsheet) => t!("filter.chip_sheet"),
        FileFormat::Software(SoftwareFormat::Presentation) => t!("filter.chip_slides"),
        FileFormat::Software(SoftwareFormat::CodeEditor) => t!("filter.chip_code"),
        FileFormat::Software(SoftwareFormat::Notebook) => t!("filter.chip_notebook"),
        FileFormat::Software(SoftwareFormat::Dataset) => t!("filter.chip_dataset"),
        FileFormat::Software(SoftwareFormat::RasterEditor) => t!("filter.chip_raster"),
        FileFormat::Software(SoftwareFormat::VectorEditor) => t!("filter.chip_vector"),
        FileFormat::Software(SoftwareFormat::Publishing) => t!("filter.chip_publishing"),
        FileFormat::Software(SoftwareFormat::VideoProject) => t!("filter.chip_video_project"),
        FileFormat::Software(SoftwareFormat::AudioProject) => t!("filter.chip_audio_project"),
        FileFormat::Software(SoftwareFormat::VideoMedia) => t!("filter.chip_video_media"),
        FileFormat::Software(SoftwareFormat::Model3d) => t!("filter.chip_model"),
        _ => return label(format),
    }
    .into_owned()
}

pub(crate) fn custom_presets(cx: &App) -> Vec<FileFormat> {
    SettingsStore::try_global(cx).map_or_else(Vec::new, |store| {
        split_file_formats(&store.read(cx).settings.search_custom_formats).0
    })
}

pub(crate) fn recommended(cx: &App) -> Vec<FileFormat> {
    let industry = Industry::current(cx);
    if industry == Industry::Custom {
        custom_presets(cx)
    } else {
        industry.formats().collect()
    }
}

#[derive(Clone)]
pub(crate) enum Action {
    More,
    Close,
    Edit(Option<FileFormat>),
    Toggle(FileFormat),
    Confirm,
    Cancel,
}

struct Editor {
    input: Entity<TextInput>,
    previous: Option<FileFormat>,
    _subscription: Subscription,
}

impl Editor {
    fn new<T: 'static>(
        previous: Option<FileFormat>,
        window: &mut Window,
        cx: &mut Context<T>,
        handle: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + 'static,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut input = TextInput::new(".py", cx).key_stop();
            if let Some(format) = &previous {
                let text = label(format);
                input.set_text(text.clone(), cx);
                input.select_range(0..text.len(), cx);
            }
            input
        });
        window.focus(&input.read(cx).focus_handle(cx), cx);
        let subscription =
            cx.subscribe_in(
                &input,
                window,
                move |this, _, event, window, cx| match event {
                    InputEvent::Changed => cx.notify(),
                    InputEvent::Confirm => handle(this, Action::Confirm, window, cx),
                    InputEvent::Cancel => handle(this, Action::Cancel, window, cx),
                },
            );
        Self {
            input,
            previous,
            _subscription: subscription,
        }
    }

    fn value(&self, cx: &App) -> Option<FileFormat> {
        FileFormat::extension(&self.input.read(cx).committed_text())
    }
}

#[derive(Default)]
pub(crate) struct Bar {
    presets: Vec<FileFormat>,
    slots: Vec<FileFormat>,
    open: bool,
    menu_revision: u64,
    editor: Option<Editor>,
    trigger: Rc<Cell<Bounds<Pixels>>>,
    popup: Rc<Cell<Bounds<Pixels>>>,
}

pub(crate) struct Change {
    pub(crate) filters: bool,
    pub(crate) restore_focus: bool,
}

impl Bar {
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    pub(crate) fn contains(&self, at: Point<Pixels>) -> bool {
        self.open && (self.trigger.get().contains(&at) || self.popup.get().contains(&at))
    }

    pub(crate) fn close(&mut self) {
        self.open = false;
        self.editor = None;
        self.popup.set(Bounds::default());
    }

    fn visible(&self, presets: &[FileFormat], selected: &[FileFormat]) -> Vec<FileFormat> {
        let mut slots = if self.presets == presets {
            self.slots.clone()
        } else {
            presets.iter().take(VISIBLE_FORMATS).cloned().collect()
        };
        for format in selected {
            if slots.contains(format) {
                continue;
            }
            if slots.len() < VISIBLE_FORMATS {
                slots.push(format.clone());
            } else if let Some(slot) = slots.iter_mut().rfind(|entry| !selected.contains(entry)) {
                *slot = format.clone();
            }
        }
        slots
    }

    pub(crate) fn change<T: 'static>(
        &mut self,
        presets: &[FileFormat],
        selected: &mut Vec<FileFormat>,
        action: Action,
        window: &mut Window,
        cx: &mut Context<T>,
        handle: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + 'static,
    ) -> Change {
        let before = selected.clone();
        let editing = self.editor.is_some();
        self.slots = self.visible(presets, selected);
        self.presets = presets.to_vec();
        match action {
            Action::More if self.open => self.close(),
            Action::More => {
                self.open = true;
                self.menu_revision = self.menu_revision.wrapping_add(1);
            }
            Action::Close => self.close(),
            Action::Edit(previous) => {
                self.editor = Some(Editor::new(previous, window, cx, handle));
            }
            Action::Cancel => self.editor = None,
            Action::Toggle(format) => {
                if let Some(index) = selected.iter().position(|entry| *entry == format) {
                    selected.remove(index);
                } else if selected.len() < FileFormat::LIMIT {
                    selected.push(format);
                }
            }
            Action::Confirm => {
                if let Some(editor) = &self.editor
                    && let Some(next) = editor.value(cx)
                {
                    if !selected.contains(&next) {
                        if let Some((old, index)) = editor.previous.as_ref().and_then(|old| {
                            selected
                                .iter()
                                .position(|entry| entry == old)
                                .map(|index| (old, index))
                        }) {
                            selected[index] = next.clone();
                            if let Some(slot) = self.slots.iter_mut().find(|entry| *entry == old) {
                                *slot = next;
                            }
                        } else if selected.len() < FileFormat::LIMIT {
                            selected.push(next);
                        }
                    }
                    self.close();
                }
            }
        }
        self.slots = self.visible(presets, selected);
        Change {
            filters: *selected != before,
            restore_focus: editing && self.editor.is_none(),
        }
    }
}

fn capsule(id: impl Into<gpui::ElementId>, selected: bool) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .min_w_0()
        .h(theme::scaled_px(24.))
        .rounded(theme::scaled_px(12.))
        .border_1()
        .border_color(if selected {
            theme::signal()
        } else {
            theme::line()
        })
        .bg(if selected {
            theme::signal_wash()
        } else {
            theme::wash()
        })
        .hover(|style| style.bg(theme::wash_strong()))
}

fn click<T: 'static>(
    cx: &Context<T>,
    handle: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + 'static,
    action: Action,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |this, _, window, cx| {
        cx.stop_propagation();
        handle(this, action.clone(), window, cx);
    })
}

fn glyph(icon: Icon) -> impl IntoElement {
    svg()
        .path(icon.path())
        .size(theme::scaled_px(15.))
        .flex_none()
        .text_color(theme::text())
}

fn format_icon(format: &FileFormat) -> Icon {
    match format {
        FileFormat::Category(group) => match group {
            TypeFilter::Folder => Icon::Folder,
            TypeFilter::Document => Icon::KfDocuments,
            TypeFilter::Image => Icon::Image,
            TypeFilter::Audio => Icon::KfMusic,
            TypeFilter::Video => Icon::KfVideos,
            TypeFilter::Archive => Icon::Zip,
            TypeFilter::Code => Icon::Terminal,
            TypeFilter::Executable => Icon::OpenWith,
        },
        FileFormat::Software(kind) => match kind {
            SoftwareFormat::WordProcessor => Icon::KfDocuments,
            SoftwareFormat::Publishing => Icon::ViewColumns,
            SoftwareFormat::Spreadsheet | SoftwareFormat::Dataset => Icon::ViewGrid,
            SoftwareFormat::Presentation => Icon::Window,
            SoftwareFormat::Pdf => Icon::FileExt,
            SoftwareFormat::CodeEditor | SoftwareFormat::Notebook => Icon::Terminal,
            SoftwareFormat::RasterEditor | SoftwareFormat::VectorEditor => Icon::Image,
            SoftwareFormat::VideoProject | SoftwareFormat::VideoMedia => Icon::KfVideos,
            SoftwareFormat::AudioProject => Icon::KfMusic,
            SoftwareFormat::Cad => Icon::Compass,
            SoftwareFormat::Bim | SoftwareFormat::Model3d => Icon::Dimensions,
            SoftwareFormat::Gis => Icon::Globe,
        },
        FileFormat::Extension(ext) => match ext.as_str() {
            "dwg" | "dxf" => Icon::Compass,
            "rvt" | "ifc" => Icon::Dimensions,
            "gpkg" | "shp" | "geojson" | "kml" => Icon::Globe,
            "ai" => Icon::Image,
            "indd" => Icon::ViewColumns,
            "mxf" | "mts" | "prproj" => Icon::KfVideos,
            "csv" | "parquet" => Icon::ViewGrid,
            "ipynb" => Icon::Terminal,
            ext => match kind_for_extension(ext) {
                FileKind::Folder => Icon::Folder,
                FileKind::Image => Icon::Image,
                FileKind::Video => Icon::KfVideos,
                FileKind::Audio => Icon::KfMusic,
                FileKind::Archive => Icon::Zip,
                FileKind::Code => Icon::Terminal,
                FileKind::Text | FileKind::Document => Icon::KfDocuments,
                FileKind::Spreadsheet => Icon::ViewGrid,
                FileKind::Presentation => Icon::Window,
                FileKind::Executable => Icon::OpenWith,
                FileKind::Shortcut => Icon::Link,
                FileKind::Font => Icon::Font,
                FileKind::DiskImage => Icon::Drive,
                FileKind::Pdf | FileKind::Other => Icon::FileExt,
            },
        },
    }
}

fn format_content(format: &FileFormat, name: String) -> gpui::Div {
    div()
        .flex()
        .min_w_0()
        .items_center()
        .justify_center()
        .gap(theme::s_4())
        .child(glyph(format_icon(format)))
        .child(div().min_w_0().truncate().child(name))
}

pub(crate) struct PresetMotion(Rc<motion::Flip<String>>);

impl Default for PresetMotion {
    fn default() -> Self {
        let positions = Rc::new(motion::Flip::default());
        positions.start();
        Self(positions)
    }
}

impl PresetMotion {
    pub(crate) fn switch(&self, before: Industry, after: Industry) {
        if before == Industry::Custom || after == Industry::Custom {
            self.0.start();
        } else {
            self.0.moved();
        }
    }
}

pub(crate) fn preset_preview(
    industry: Industry,
    revision: u64,
    movement: &PresetMotion,
) -> AnyElement {
    movement.0.frame();
    let preview = div()
        .relative()
        .flex()
        .flex_wrap()
        .gap(theme::s_4())
        .text_size(theme::fs_12())
        .children(industry.formats().enumerate().map(|(index, format)| {
            let name = label(&format);
            let chip = capsule(("industry-format", index), false)
                .debug_selector(move || format!("industry-format-{index}"))
                .flex_none()
                .px(theme::s_8())
                .tooltip_below(name.clone())
                .child(format_content(&format, compact_label(&format)));
            movement.0.row(name, chip.into_any_element())
        }));
    if revision > 0 && motion::enabled() {
        preview
            .with_animation(("industry-formats", revision), motion::drawer(), |el, t| {
                motion::slide_in(el, t, 0., 5.)
            })
            .into_any_element()
    } else {
        preview.into_any_element()
    }
}

fn option<T: 'static>(
    id: (&'static str, usize),
    selector: String,
    format: FileFormat,
    compact: bool,
    selected: &[FileFormat],
    cx: &Context<T>,
    handle: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + 'static,
) -> Stateful<gpui::Div> {
    let name = label(&format);
    let display = if compact {
        compact_label(&format)
    } else {
        name.clone()
    };
    let on = selected.contains(&format);
    let enabled = on || selected.len() < FileFormat::LIMIT;
    capsule(id, on)
        .debug_selector(move || selector)
        .a11y_toggle(name.clone(), on)
        .tooltip_below(name)
        .justify_center()
        .px(theme::s_6())
        .child(
            format_content(&format, display)
                .debug_selector(move || format!("{}-content-{}", id.0, id.1)),
        )
        .when(enabled, |d| {
            d.cursor_pointer()
                .on_click(click(cx, handle, Action::Toggle(format)))
        })
        .when(!enabled, |d| {
            d.opacity(0.55)
                .a11y_node(gpui::accesskit::Node::set_disabled)
        })
}

pub(crate) fn row<T: 'static>(
    id: &'static str,
    state: &Bar,
    presets: &[FileFormat],
    selected: &[FileFormat],
    cx: &Context<T>,
    handle: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + Copy + 'static,
) -> Stateful<gpui::Div> {
    let slots = state.visible(presets, selected);
    let trigger = Rc::clone(&state.trigger);
    let open = state.open;
    let hidden = selected.iter().any(|format| !slots.contains(format));
    let more = capsule("format-more", state.open || hidden)
        .debug_selector(|| "format-more".to_owned())
        .a11y_button(t!("filter.more_formats"))
        .aria_expanded(state.open)
        .tooltip_below(t!("filter.more_formats").into_owned())
        .relative()
        .flex_none()
        .px(theme::s_6())
        .cursor_pointer()
        .child(
            canvas(
                move |bounds, window, _| {
                    if trigger.replace(bounds) != bounds && open {
                        window.on_next_frame(|window, _| window.refresh());
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .child(glyph(Icon::More))
        .on_click(click(cx, handle, Action::More));
    let strip = div()
        .id("format-strip")
        .flex()
        .items_center()
        .min_w_0()
        .w(theme::scaled_px(CHIP_WIDTH * VISIBLE_FORMATS as f32)
            + theme::s_4() * (VISIBLE_FORMATS - 1))
        .gap(theme::s_4())
        .overflow_x_scroll()
        .children(slots.iter().cloned().enumerate().map(|(index, format)| {
            let key = format!("{index}-{}", label(&format));
            let chip = option(
                ("format-option", index),
                format!("format-option-{index}"),
                format,
                true,
                selected,
                cx,
                handle,
            )
            .relative()
            .flex_none()
            .px(theme::s_4())
            .w(theme::scaled_px(CHIP_WIDTH));
            if motion::enabled() {
                chip.with_animation(key, motion::enter(), |el, t| {
                    motion::slide_in(el, t, 4., 0.)
                })
                .into_any_element()
            } else {
                chip.into_any_element()
            }
        }));
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .a11y(gpui::Role::Group, t!("filter.file_formats"))
        .flex()
        .min_w_0()
        .items_center()
        .gap(theme::s_4())
        .text_size(theme::fs_12())
        .text_color(theme::text())
        .child(strip)
        .child(more)
        .when(state.open, |d| {
            d.child(menu(state, presets, selected, &slots, cx, handle))
        })
}

fn menu<T: 'static>(
    state: &Bar,
    presets: &[FileFormat],
    selected: &[FileFormat],
    slots: &[FileFormat],
    cx: &Context<T>,
    handle: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + Copy + 'static,
) -> AnyElement {
    let bounds = Rc::clone(&state.popup);
    let trigger = Rc::clone(&state.trigger);
    let panel = div()
        .id("format-menu")
        .debug_selector(|| "format-menu".to_owned())
        .a11y(gpui::Role::Group, t!("filter.more_formats"))
        .relative()
        .occlude()
        .w(theme::scaled_px(298.))
        .max_h(theme::scaled_px(MENU_HEIGHT - 12.))
        .overflow_y_scroll()
        .p(theme::s_8())
        .text_size(theme::fs_12())
        .text_color(theme::text())
        .map(|d| theme::flyout_surface(d, false))
        .on_mouse_down_out(
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                if !trigger.get().contains(&event.position) {
                    handle(this, Action::Close, window, cx);
                }
            }),
        )
        .child(
            canvas(
                move |bounds_at, _, _| bounds.set(bounds_at),
                |_, (), _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .child(if let Some(editor) = &state.editor {
            editor_form(editor, cx, handle).into_any_element()
        } else {
            menu_choices(presets, selected, slots, cx, handle).into_any_element()
        });
    let panel = if motion::enabled() {
        panel
            .with_animation(
                ("format-menu-in", state.menu_revision),
                motion::enter(),
                |el, t| motion::slide_in(el, t, 0., -4.),
            )
            .into_any_element()
    } else {
        panel.into_any_element()
    };
    let trigger = state.trigger.get();
    deferred(
        anchored()
            .anchor(Anchor::TopRight)
            .position(point(trigger.right(), trigger.bottom() + theme::s_4()))
            .snap_to_window_with_margin(theme::s_8())
            .child(panel),
    )
    .with_priority(3)
    .into_any_element()
}

fn menu_choices<T: 'static>(
    presets: &[FileFormat],
    selected: &[FileFormat],
    slots: &[FileFormat],
    cx: &Context<T>,
    handle: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + Copy + 'static,
) -> gpui::Div {
    let mut options: Vec<_> = TypeFilter::ALL
        .into_iter()
        .filter(|kind| *kind != TypeFilter::Folder)
        .map(FileFormat::Category)
        .collect();
    for format in presets.iter().chain(slots).chain(selected) {
        if !options.contains(format) {
            options.push(format.clone());
        }
    }
    for software in SoftwareFormat::ALL {
        let format = FileFormat::Software(software);
        if !options.contains(&format) {
            options.push(format);
        }
    }
    let entries = options
        .into_iter()
        .enumerate()
        .map(|(index, format)| {
            let edit = matches!(format, FileFormat::Extension(_)) && selected.contains(&format);
            let chip = option(
                ("format-menu-option", index),
                format!("format-menu-option-{index}"),
                format.clone(),
                false,
                selected,
                cx,
                handle,
            );
            div()
                .flex()
                .items_center()
                .gap(theme::s_4())
                .child(chip)
                .when(edit, |d| {
                    d.child(
                        capsule(("format-edit", index), false)
                            .debug_selector(move || format!("format-edit-{index}"))
                            .a11y_button(t!("filter.edit_format", name = label(&format)))
                            .tooltip_below(
                                t!("filter.edit_format", name = label(&format)).into_owned(),
                            )
                            .px(theme::s_4())
                            .cursor_pointer()
                            .child(glyph(Icon::Rename))
                            .on_click(click(cx, handle, Action::Edit(Some(format)))),
                    )
                })
                .into_any_element()
        })
        .collect::<Vec<_>>();
    let add = (selected.len() < FileFormat::LIMIT).then(|| {
        div().flex().child(
            capsule("format-add", false)
                .debug_selector(|| "format-add".to_owned())
                .a11y_button(t!("filter.file_extension"))
                .px(theme::s_6())
                .gap(theme::s_4())
                .cursor_pointer()
                .child(glyph(Icon::Plus))
                .child(t!("filter.file_extension").into_owned())
                .on_click(click(cx, handle, Action::Edit(None))),
        )
    });
    div()
        .flex()
        .flex_col()
        .gap(theme::s_4())
        .children(add)
        .child(div().flex().flex_wrap().gap(theme::s_4()).children(entries))
}

fn editor_form<T: 'static>(
    editor: &Editor,
    cx: &Context<T>,
    handle: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + Copy + 'static,
) -> gpui::Div {
    let valid = editor.value(cx).is_some();
    div()
        .flex()
        .items_center()
        .gap(theme::s_4())
        .child(
            capsule("format-extension", false)
                .debug_selector(|| "format-extension".to_owned())
                .flex_1()
                .min_w_0()
                .px(theme::s_8())
                .a11y(gpui::Role::Group, t!("filter.file_extension"))
                .child(editor.input.clone()),
        )
        .child(
            capsule("format-confirm", false)
                .flex_none()
                .px(theme::s_6())
                .a11y_button(t!("filter.apply_format"))
                .tooltip_below(t!("filter.apply_format").into_owned())
                .child(glyph(Icon::Check))
                .when(valid, |d| {
                    d.cursor_pointer()
                        .on_click(click(cx, handle, Action::Confirm))
                })
                .when(!valid, |d| {
                    d.opacity(0.55)
                        .a11y_node(gpui::accesskit::Node::set_disabled)
                }),
        )
        .child(
            capsule("format-cancel", false)
                .flex_none()
                .px(theme::s_6())
                .a11y_button(t!("filter.cancel_format"))
                .tooltip_below(t!("filter.cancel_format").into_owned())
                .cursor_pointer()
                .child(glyph(Icon::Close))
                .on_click(click(cx, handle, Action::Cancel)),
        )
}

pub(crate) fn custom_chooser<T: 'static>(
    state: &Bar,
    selected: &[FileFormat],
    cx: &Context<T>,
    handle: impl Fn(&mut T, Action, &mut Window, &mut Context<T>) + Copy + 'static,
) -> Stateful<gpui::Div> {
    div()
        .id("welcome-custom-formats")
        .debug_selector(|| "welcome-custom-formats".to_owned())
        .child(if let Some(editor) = &state.editor {
            editor_form(editor, cx, handle)
        } else {
            menu_choices(&[], selected, &[], cx, handle)
        })
}
