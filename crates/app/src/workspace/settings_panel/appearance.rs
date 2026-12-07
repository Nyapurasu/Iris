//! Settings › Appearance: theme, material, accent, tint, the background image, then the font,
//! size, tabs and language. The page's own state is the accent and image boxes, the image's
//! thumbnail and the installed fonts.

use std::borrow::Cow;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable as _, SharedString,
    Window, div, prelude::*, px, svg,
};
use rust_i18n::t;

use super::rows::{
    OptionFont, Ui, card, choice, choice_with, expander, group, nested, nested_row, row, row_icon,
    set, switch, text_button,
};
use super::tiles::{THEME_TILE, pick, radio_group, swatch, theme_tiles};
use super::{Browse, Page, SettingsEvent, SettingsPanel};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::keynav::KeyStop as _;
use crate::settings::{
    Accent, Density, LastTabAction, Material, NewTabAction, Settings, SettingsStore, TabLayout,
    Tint,
};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{self, PickerColor};
use crate::workspace::chosen_accent;

#[expect(
    clippy::too_many_lines,
    reason = "the page's cards, in the order shown"
)]
pub(super) fn draw(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> Vec<AnyElement> {
    let Page {
        s,
        panel: page,
        ui,
        window,
    } = *p;
    // Whether a tile group has the focus, and by keyboard (the picked tile shows the ring).
    let keys = |focus: &FocusHandle| {
        let focused = focus.is_focused(window);
        (focused, focused && window.last_input_was_keyboard())
    };
    let material = card(
        Icon::Window,
        t!("settings.backdrop"),
        Some(t!("settings.material_desc")),
        if theme::mica_available() {
            choice(
                "material",
                &[
                    (Material::Mica, t!("material.mica")),
                    (Material::MicaAlt, t!("material.mica_alt")),
                    (Material::Acrylic, t!("material.acrylic")),
                    (Material::Solid, t!("material.solid")),
                ],
                s.material,
                |st, v| st.material = v,
                ui,
            )
        } else {
            div()
                .text_color(theme::text_muted())
                .child(t!("material.solid").into_owned())
                .into_any_element()
        },
    );
    let theme_card = stacked_card(
        "theme",
        Icon::Theme,
        t!("settings.theme"),
        None,
        theme_tiles(s, &page.radios[0], keys(&page.radios[0]), THEME_TILE),
    );
    let [
        accent,
        background,
        font,
        scale,
        density,
        animations,
        tabs,
        sidebar_peek,
        sidebar_follow,
    ] = [
        accent_card(s, page, window, cx),
        expander(
            "background",
            Icon::Image,
            t!("settings.background"),
            t!("settings.background_desc"),
            background_summary(s, page),
            page.expanded.contains("background"),
            background_body(s, page, window, cx),
            ui,
            cx,
        ),
        font_card(s, &page.fonts, ui),
        card(
            Icon::Dimensions,
            t!("settings.ui_scale"),
            None,
            choice(
                "ui-scale",
                &theme::SCALES.map(|pct| (pct, Cow::Owned(format!("{pct}%")))),
                s.ui_scale,
                |st, v: u32| st.ui_scale = v,
                ui,
            ),
        ),
        card(
            Icon::Density,
            t!("settings.list_density"),
            None,
            choice(
                "density",
                &[
                    (Density::Compact, t!("density.compact")),
                    (Density::Standard, t!("density.standard")),
                    (Density::Comfortable, t!("density.comfortable")),
                ],
                s.density,
                |st, v| st.density = v,
                ui,
            ),
        ),
        card(
            Icon::Sparkles,
            t!("settings.animations"),
            Some(t!("settings.animations_desc")),
            switch(
                "animations",
                crate::motion::resolve_preference(s.animations),
                |st| {
                    st.animations = Some(!crate::motion::resolve_preference(st.animations));
                },
            ),
        ),
        tabs_card(s, ui),
        // Also on the right-click menu of the collapsed sidebar; off by default.
        card(
            Icon::PanelLeftOpen,
            t!("settings.sidebar_peek"),
            None,
            switch("sidebar-peek", s.sidebar_peek, |st| {
                st.sidebar_peek = !st.sidebar_peek;
            }),
        ),
        card(
            Icon::Sidebar,
            t!("settings.sidebar_follow"),
            None,
            switch("sidebar-follow", s.sidebar_follow, |st| {
                st.sidebar_follow = !st.sidebar_follow;
            }),
        ),
    ];
    let colors = vec![
        theme_card,
        accent,
        material,
        tint_card(s, page, window, cx),
        background,
    ];
    vec![
        group(Some(t!("settings.group_colors")), colors),
        group(
            Some(t!("settings.group_layout")),
            vec![font, scale, density, animations],
        ),
        group(
            Some(t!("settings.group_tabs_sidebar")),
            vec![
                tabs,
                sidebar_peek,
                sidebar_follow,
                card(
                    Icon::Sidebar,
                    t!("settings.edit_layout"),
                    None,
                    text_button(
                        "edit-layout",
                        t!("settings.edit_layout"),
                        cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(SettingsEvent::EditLayout)),
                    ),
                ),
            ],
        ),
    ]
}

/// The background image card's thumbnail.
pub(super) struct BackdropThumb {
    path: PathBuf,
    /// `None` while decoding.
    image: Option<std::sync::Arc<gpui::RenderImage>>,
    /// The file couldn't be read or decoded.
    failed: bool,
}

/// Thumbnail and preview size in the background image card.
const BACKDROP_THUMB: (f32, f32) = (160., 100.);
/// Decoded size: twice the thumbnail, for high-DPI screens.
const BACKDROP_THUMB_PX: u32 = 320;
fn slider_w() -> gpui::Pixels {
    crate::theme::scaled_px(240.)
}

/// Hue strip step in degrees and number of steps.

/// Accent color for the hex input; defaults to Iris Purple.
pub(super) fn accent_color(accent: Accent) -> u32 {
    chosen_accent(accent).unwrap_or(theme::IRIS_ACCENT)
}

/// Tabs: where they go, with tab-behavior choices clearly nested underneath (#90).
fn tabs_card(s: &Settings, ui: &Ui) -> AnyElement {
    let tab_icon = match s.tab_layout {
        TabLayout::Vertical => Icon::TabsSide,
        TabLayout::Horizontal => Icon::TabsTop,
    };
    nested(
        card(
            tab_icon,
            t!("settings.tabs"),
            None,
            choice(
                "tabs",
                &[
                    (TabLayout::Vertical, t!("settings.tabs_side")),
                    (TabLayout::Horizontal, t!("settings.tabs_top")),
                ],
                s.tab_layout,
                |st, v| st.tab_layout = v,
                ui,
            ),
        ),
        vec![
            nested_row(
                Icon::TabOpen,
                t!("settings.one_tab_per_folder"),
                None,
                switch("one-tab-per-folder", s.one_tab_per_folder, |st| {
                    st.one_tab_per_folder = !st.one_tab_per_folder;
                }),
            ),
            nested_row(
                Icon::TabNew,
                t!("settings.new_tab"),
                None,
                choice(
                    "new-tab",
                    &[
                        (NewTabAction::GoToFolder, t!("settings.new_tab_box")),
                        (NewTabAction::Home, t!("settings.new_tab_home")),
                        (NewTabAction::CurrentFolder, t!("settings.new_tab_here")),
                    ],
                    s.new_tab,
                    |st, v| st.new_tab = v,
                    ui,
                ),
            ),
            nested_row(
                Icon::Close,
                t!("settings.last_tab"),
                None,
                choice(
                    "last-tab",
                    &[
                        (LastTabAction::CloseWindow, t!("settings.last_tab_close")),
                        (LastTabAction::Home, t!("settings.last_tab_home")),
                    ],
                    s.last_tab,
                    |st, v| st.last_tab = v,
                    ui,
                ),
            ),
        ],
    )
}

/// Right side of an expander header: the current value as text.
fn tint_options(current: Tint) -> Vec<(Tint, Cow<'static, str>)> {
    let mut options = vec![
        (Tint::None, t!("tint.none")),
        (Tint::Accent, t!("tint.accent")),
        (Tint::Paper, t!("tint.paper")),
    ];
    options.extend(
        theme::ACCENT_PRESETS
            .iter()
            .map(|&(name, color)| (Tint::Color(color), accent_name(name))),
    );
    if let Tint::Color(color) = current
        && !options.iter().any(|(item, _)| *item == current)
    {
        options.push((current, Cow::Owned(Accent::hex(color))));
    }
    options
}

/// Accent options: a preview tile per swatch, plus custom (hue strip and hex input).
fn accent_card(
    s: &Settings,
    page: &SettingsPanel,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let focus = &page.radios[1];
    let current = s.accent;
    let focused = focus.is_focused(window);
    let held = (focused, focused && window.last_input_was_keyboard());
    let mut options = vec![(
        ("accent", 0),
        t!("accent.iris_purple").into_owned(),
        Accent::IrisPurple,
        theme::accent_default(),
    )];
    options.extend(
        theme::ACCENT_PRESETS
            .iter()
            .enumerate()
            .map(|(ix, &(name, color))| {
                (
                    ("accent", ix + 1),
                    accent_name(name).into_owned(),
                    Accent::Color(color),
                    theme::accent_preview(color),
                )
            }),
    );
    if cfg!(windows) {
        let system = crate::platform::sys::system_accent().unwrap_or(0x0078d7);
        options.push((
            ("accent-windows", 0),
            t!("settings.accent_windows").into_owned(),
            Accent::Windows,
            theme::accent_preview(system),
        ));
    }
    let mut picks = Vec::new();
    let mut at = None;
    let tiles = options
        .into_iter()
        .enumerate()
        .map(|(ix, (id, label, accent, preview))| {
            let selected = current == accent;
            if selected {
                at = Some(ix);
            }
            let pick = pick(move |st| st.accent = accent, held, selected);
            picks.push(Rc::clone(&pick.0));
            let face = if accent == Accent::Windows {
                let square = || div().size(theme::scaled_px(7.)).bg(preview);
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(1.))
                    .bg(theme::wash())
                    .children(
                        (0..2).map(|_| div().flex().gap(px(1.)).child(square()).child(square())),
                    )
            } else {
                div().size_full().bg(preview)
            };
            swatch(id, label, selected, face.into_any_element(), &pick)
        })
        .collect();
    let tiles = radio_group(
        "accent-tiles",
        t!("settings.accent"),
        focus,
        picks,
        at,
        tiles,
    )
    .gap(theme::s_4());
    stacked_card(
        "accent",
        Icon::Accent,
        t!("settings.accent"),
        Some(t!("settings.accent_desc")),
        swatch_controls(
            tiles,
            picker_button(ColorTarget::Accent, accent_color(current), cx),
        ),
    )
}

fn stacked_card(
    id: &'static str,
    icon: Icon,
    title: Cow<'static, str>,
    desc: Option<Cow<'static, str>>,
    control: AnyElement,
) -> AnyElement {
    let lit = super::search::note(&title, desc.as_deref());
    let spoken = desc.as_ref().map(|d| SharedString::from(d.to_string()));
    let card = div()
        .debug_selector(move || id.to_owned())
        .px(theme::s_16())
        .py(theme::s_12())
        .flex()
        .flex_col()
        .gap(theme::s_12())
        .when(crate::a11y::active(), |d| {
            d.child(crate::a11y::described_scope(
                title.to_string().into(),
                spoken,
            ))
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::s_16())
                .child(row_icon(icon, theme::text_muted()))
                .child(super::rows::row_text(
                    title.into_owned().into(),
                    desc.map(super::rows::row_desc),
                )),
        )
        .child(control)
        .when(crate::a11y::active(), |d| {
            d.child(crate::a11y::end_label_scope())
        });
    super::search::light(card, lit)
}

fn swatch_controls(tiles: impl IntoElement, button: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(theme::s_8())
        .child(tiles)
        .child(button)
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ColorTarget {
    Accent,
    Tint,
}
impl ColorTarget {
    fn title(self) -> Cow<'static, str> {
        match self {
            Self::Accent => t!("settings.accent"),
            Self::Tint => t!("settings.tint"),
        }
    }
}
fn picker_button(target: ColorTarget, rgb: u32, cx: &Context<SettingsPanel>) -> AnyElement {
    text_button(
        if target == ColorTarget::Accent {
            "custom-accent"
        } else {
            "custom-tint"
        },
        t!("settings.view_colors"),
        cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.accent_closing = None;
            this.picker_target = target;
            this.custom_accent = Some(PickerColor::from_rgb(rgb));
            this.accent_input
                .update(cx, |input, cx| input.set_text(Accent::hex(rgb), cx));
            window.focus(&this.accent_input.focus_handle(cx), cx);
            cx.notify();
        }),
    )
}

fn tint_color(s: &Settings) -> u32 {
    match s.tint {
        Tint::Color(c) => c,
        Tint::Paper => u32::from(theme::paper_preview(None)) >> 8,
        Tint::None => u32::from(theme::tint_preview(None)) >> 8,
        Tint::Accent => accent_color(s.accent),
    }
}

fn tint_card(
    s: &Settings,
    page: &SettingsPanel,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let focus = &page.radios[2];
    let held = (
        focus.is_focused(window),
        focus.is_focused(window) && window.last_input_was_keyboard(),
    );
    let mut picks = Vec::new();
    let mut at = None;
    let tiles = tint_options(s.tint)
        .into_iter()
        .enumerate()
        .map(|(ix, (tint, label))| {
            let selected = tint == s.tint;
            if selected {
                at = Some(ix);
            }
            let pick = pick(move |st| st.tint = tint, held, selected);
            picks.push(Rc::clone(&pick.0));
            let face = match tint {
                Tint::Color(color) => div().size_full().bg(gpui::rgb(color)),
                _ => {
                    let (icon, base, ink) = match tint {
                        Tint::None => (Icon::Close, theme::tint_preview(None), theme::text_muted()),
                        Tint::Accent => (Icon::Accent, theme::wash(), theme::signal()),
                        _ => (
                            Icon::Window,
                            theme::paper_preview(None),
                            theme::text_muted(),
                        ),
                    };
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(base)
                        .child(
                            svg()
                                .path(icon.path())
                                .size(theme::icon_sm())
                                .text_color(ink),
                        )
                }
            };
            swatch(
                ("tint", ix),
                label.into_owned(),
                selected,
                face.into_any_element(),
                &pick,
            )
        })
        .collect();
    let tiles =
        radio_group("tint-tiles", t!("settings.tint"), focus, picks, at, tiles).gap(theme::s_4());
    let value = s.tint_strength.min(100);
    let strength_label = t!("settings.tint_strength");
    let strength_match = super::search::note(&strength_label, None);
    let controls = div()
        .flex()
        .flex_col()
        .gap(theme::s_12())
        .child(swatch_controls(
            tiles,
            picker_button(ColorTarget::Tint, tint_color(s), cx),
        ))
        .child(super::search::light(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(theme::s_8())
                .child(strength_label.into_owned())
                .child(percent_slider(
                    "tint-strength",
                    t!("settings.tint_strength"),
                    value,
                    Rc::clone(&page.tint_slider_drag),
                    |value, cx| set(cx, |st| st.tint_strength = value),
                ))
                .child(format!("{value}%")),
            strength_match,
        ));
    stacked_card(
        "tint-card",
        Icon::Palette,
        t!("settings.tint"),
        None,
        controls.into_any_element(),
    )
}

pub(super) fn accent_dialog(
    panel: &SettingsPanel,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> Option<AnyElement> {
    panel
        .custom_accent
        .or_else(|| panel.accent_closing.as_ref().map(|g| g.value))
        .map(|color| {
            let leaving = panel
                .accent_closing
                .as_ref()
                .map(|g| g.id("color-picker-exit"));
            let code = if leaving.is_some() {
                crate::components::field_frame(false).child(format!("#{:06X}", color.rgb()))
            } else {
                crate::components::field(&panel.accent_input, window, cx)
            }
            .debug_selector(|| "accent-code".to_owned())
            .w(theme::scaled_px(96.))
            .h(theme::h_ctl_sm())
            .text_size(theme::fs_12());

            crate::components::Dialog::new("accent-picker", panel.picker_target.title())
                .leaving(leaving)
                .focus_scope(&panel.accent_picker_focus)
                .on_dismiss(cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                    this.close_accent(window, cx);
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::s_12())
                        .child(color_surface(color, false, cx))
                        .child(color_surface(color, true, cx))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(theme::s_8())
                                .child(
                                    div()
                                        .w(theme::scaled_px(64.))
                                        .h(theme::h_ctl_sm())
                                        .rounded(theme::r_4())
                                        .border_1()
                                        .border_color(theme::line())
                                        .bg(gpui::rgb(color.rgb())),
                                )
                                .child("HEX")
                                .child(code),
                        ),
                )
                .buttons(
                    div()
                        .flex()
                        .justify_end()
                        .gap(theme::s_8())
                        .child(text_button(
                            "cancel-accent",
                            t!("confirm.cancel"),
                            cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.close_accent(window, cx)
                            }),
                        ))
                        .child(
                            crate::components::Button::new(
                                "close-accent",
                                t!("settings.layout_done").into_owned(),
                            )
                            .variant(crate::components::ButtonVariant::Primary)
                            .key_stop()
                            .disabled(
                                Accent::parse_hex(&panel.accent_input.read(cx).committed_text())
                                    .is_none(),
                            )
                            .on_click(cx.listener(
                                |this, _: &ClickEvent, window, cx| this.apply_accent(window, cx),
                            )),
                        ),
                )
                .into_any_element()
        })
}

/// Font: every installed font, with the default first.
fn font_card(s: &Settings, fonts: &std::rc::Rc<Vec<SharedString>>, ui: &Ui) -> AnyElement {
    let mut options: Vec<(usize, Cow<'static, str>)> = vec![(0, t!("settings.font_default"))];
    options.extend(
        fonts
            .iter()
            .enumerate()
            .map(|(ix, name)| (ix + 1, Cow::Owned(name.to_string()))),
    );
    // Fonts still loading, or the font was removed: show the configured name anyway.
    let mut current = fonts
        .iter()
        .position(|name| name.as_ref() == s.font)
        .map_or(0, |ix| ix + 1);
    if current == 0 && !s.font.is_empty() {
        current = options.len();
        options.push((current, Cow::Owned(s.font.clone())));
    }
    // Each option is drawn in its own font; "Default" in the default UI font.
    let names: std::rc::Rc<Vec<SharedString>> = std::rc::Rc::new(
        options
            .iter()
            .enumerate()
            .map(|(ix, (_, name))| {
                if ix == 0 {
                    SharedString::from(theme::DEFAULT_UI_FONT)
                } else {
                    SharedString::from(name.to_string())
                }
            })
            .collect(),
    );
    let font_of: OptionFont = {
        let names = Rc::clone(&names);
        std::rc::Rc::new(move |ix: usize| names.get(ix).cloned())
    };
    // Live sample under the name, in the chosen font.
    let sample = div()
        .text_size(theme::fs_13())
        .text_color(theme::text_muted())
        .when_some(names.get(current).cloned(), gpui::Styled::font_family)
        .child(t!("settings.font_sample").into_owned())
        .into_any_element();
    let fonts = Rc::clone(fonts);
    row(
        Icon::Font,
        t!("settings.font").into_owned().into(),
        Some(sample),
        choice_with(
            "font",
            &options,
            current,
            move |ix: usize, cx| {
                let fonts = Rc::clone(&fonts);
                set(cx, move |st| {
                    if ix == 0 {
                        st.font.clear();
                    } else if let Some(name) = fonts.get(ix - 1) {
                        st.font = name.to_string();
                    }
                });
            },
            Some(font_of),
            ui,
        ),
    )
}

/// Right side of the background image header: a small thumbnail and the file name.
fn background_summary(s: &Settings, page: &SettingsPanel) -> AnyElement {
    let name = s
        .background_image
        .as_ref()
        .and_then(|p| p.file_name())
        .map_or_else(
            || t!("settings.background_none").into_owned(),
            |n| n.to_string_lossy().into_owned(),
        );
    let image = page.backdrop.as_ref().and_then(|t| t.image.clone());
    div()
        .flex()
        .items_center()
        .gap(theme::s_8())
        .children(image.map(|image| {
            div()
                .w(crate::theme::scaled_px(32.))
                .h(crate::theme::scaled_px(20.))
                .flex_none()
                .rounded(theme::r_4())
                .overflow_hidden()
                .border_1()
                .border_color(theme::line())
                .child(
                    gpui::img(image)
                        .size_full()
                        .object_fit(gpui::ObjectFit::Cover),
                )
        }))
        .child(
            div()
                .max_w(crate::theme::scaled_px(220.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(theme::fs_12())
                .text_color(theme::text_muted())
                .child(name),
        )
        .into_any_element()
}

/// Background image: thumbnail of the chosen file with Browse and Clear (or paste a path and
/// press Enter), then opacity with a live preview of the file list paper. Can also be set from an
/// image's context menu.
#[expect(
    clippy::too_many_lines,
    reason = "The card's two parts (choosing the image, then how strongly it shows) are kept together"
)]
fn background_body(
    s: &Settings,
    page: &SettingsPanel,
    window: &Window,
    cx: &mut Context<SettingsPanel>,
) -> AnyElement {
    let (thumb_w, thumb_h) = BACKDROP_THUMB;
    let input = &page.image_input;
    let field = crate::components::field(input, window, cx).w_full();
    let thumb = page.backdrop.as_ref();
    let image = thumb.and_then(|t| t.image.clone());
    // Thumbnail, or what stands in for it: nothing chosen, still decoding, or unreadable.
    let placeholder = |icon: Icon, text: Option<String>| {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(theme::s_4())
            .bg(theme::wash())
            .text_size(theme::fs_12())
            .text_color(theme::text_subtle())
            .child(
                svg()
                    .path(icon.path())
                    .size(theme::s_20())
                    .text_color(theme::text_disabled()),
            )
            .children(text)
            .into_any_element()
    };
    let thumbnail = match (s.background_image.is_some(), &image, thumb) {
        (false, _, _) => placeholder(
            Icon::Image,
            Some(t!("settings.background_none").into_owned()),
        ),
        (true, Some(image), _) => gpui::img(Arc::clone(image))
            .size_full()
            .object_fit(gpui::ObjectFit::Cover)
            .into_any_element(),
        (true, None, Some(t)) if t.failed => placeholder(
            Icon::Close,
            Some(t!("settings.background_unreadable").into_owned()),
        ),
        (true, None, _) => placeholder(Icon::Image, None),
    };
    let frame = |child: AnyElement| {
        div()
            .w(px(thumb_w))
            .h(px(thumb_h))
            .flex_none()
            .rounded(theme::r_8())
            .overflow_hidden()
            .border_1()
            .border_color(theme::line_strong())
            .child(child)
    };
    let browse = text_button(
        "background-browse",
        t!("settings.browse"),
        cx.listener(|_, _: &ClickEvent, _, cx| {
            cx.emit(SettingsEvent::Browse(Browse::BackgroundImage));
        }),
    );
    let chooser = div()
        .flex()
        .items_center()
        .gap(theme::s_16())
        .child(frame(thumbnail))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::s_8())
                .child(field)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::s_8())
                        .child(browse)
                        .when(s.background_image.is_some(), |d| {
                            d.child(text_button(
                                "background-clear",
                                t!("settings.background_clear"),
                                |_, _, cx| set(cx, |st| st.background_image = None),
                            ))
                        }),
                )
                .child(
                    div()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_subtle())
                        .child(t!("settings.background_hint").into_owned()),
                ),
        );
    let opacity = s.background_opacity.min(100);
    // Live preview: the file list paper with the image at this opacity under a few rows.
    let preview = {
        let line = |width: f32, color: gpui::Rgba| {
            div()
                .h(crate::theme::scaled_px(4.))
                .w(px(width))
                .rounded(theme::R_FULL)
                .bg(color)
        };
        let row = |selected: bool, width: f32| {
            div()
                .h(crate::theme::scaled_px(16.))
                .px(theme::s_6())
                .flex()
                .items_center()
                .gap(theme::s_6())
                .rounded(theme::r_4())
                .when(selected, |d| d.bg(theme::selection()))
                .child(
                    div()
                        .size(crate::theme::scaled_px(8.))
                        .rounded(theme::r_4())
                        .bg(theme::text_disabled()),
                )
                .child(line(
                    width,
                    if selected {
                        theme::text_muted()
                    } else {
                        theme::text_disabled()
                    },
                ))
        };
        div()
            .size_full()
            .relative()
            .bg(theme::surface())
            .children(image.map(|image| {
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .opacity(f32::from(opacity) / 100.)
                    .child(
                        gpui::img(image)
                            .size_full()
                            .object_fit(gpui::ObjectFit::Cover),
                    )
            }))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .p(theme::s_8())
                    .flex()
                    .flex_col()
                    .gap(theme::s_4())
                    .child(row(false, 70.))
                    .child(row(true, 52.))
                    .child(row(false, 84.))
                    .child(row(false, 60.))
                    .child(row(false, 76.)),
            )
            .into_any_element()
    };
    let strength = div()
        .flex()
        .items_center()
        .gap(theme::s_16())
        .child(frame(preview))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::s_8())
                .child(t!("settings.background_opacity").into_owned())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::s_12())
                        .child(percent_slider(
                            "backdrop-opacity",
                            t!("settings.background_opacity"),
                            opacity,
                            Rc::clone(&page.slider_drag),
                            set_backdrop_opacity,
                        ))
                        .child(
                            div()
                                .w(crate::theme::scaled_px(40.))
                                .text_color(theme::text_muted())
                                .child(format!("{opacity}%")),
                        ),
                )
                .child(
                    div()
                        .text_size(theme::fs_12())
                        .text_color(theme::text_subtle())
                        .child(t!("settings.background_preview").into_owned()),
                ),
        );
    div()
        .flex()
        .flex_col()
        .gap(theme::s_16())
        .child(chooser)
        .child(div().h(px(1.)).bg(theme::line()))
        .child(strength)
        .into_any_element()
}

/// Opacity slider, 0 to 100 %. Press anywhere on it to jump there, drag to adjust; the setting
/// (and the list behind) follows while dragging.
fn percent_slider(
    id: &'static str,
    label: Cow<'static, str>,
    value: u8,
    dragging: Rc<std::cell::Cell<bool>>,
    update: fn(u8, &mut App),
) -> AnyElement {
    let value = value.min(100);
    let track = crate::slider::slider(
        f32::from(value) / 100.,
        dragging,
        // 0 to 1 in, 0 to 100 out: the cast can't truncate.
        std::rc::Rc::new(move |fraction: f32, _: &mut Window, cx: &mut App| {
            update((fraction * 100.).round() as u8, cx);
        }),
    )
    .w(slider_w());
    // A tab stop of its own: Left and Right move it by 5, Page Up and Page Down by 20, Home and
    // End to either end, as a Windows slider (#322).
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .a11y(gpui::Role::Slider, label.into_owned())
        .a11y_node(move |node| {
            node.set_numeric_value(f64::from(value));
            node.set_min_numeric_value(0.);
            node.set_max_numeric_value(100.);
            node.set_numeric_value_step(5.);
        })
        .key_stop()
        .rounded(theme::r_8())
        .on_key_down(move |event: &gpui::KeyDownEvent, _, cx| {
            if event.keystroke.modifiers.modified() {
                return;
            }
            let to = match event.keystroke.key.as_str() {
                "left" | "down" => value.saturating_sub(5),
                "right" | "up" => value.saturating_add(5).min(100),
                "pagedown" => value.saturating_sub(20),
                "pageup" => value.saturating_add(20).min(100),
                "home" => 0,
                "end" => 100,
                _ => return,
            };
            cx.stop_propagation();
            update(to, cx);
        })
        .child(track)
        .into_any_element()
}

fn set_backdrop_opacity(value: u8, cx: &mut App) {
    if SettingsStore::global(cx)
        .read(cx)
        .settings
        .background_opacity
        != value
    {
        set(cx, |st| st.background_opacity = value);
    }
}

/// Swatch name, shown as the hover tooltip.
fn accent_name(name: &str) -> Cow<'static, str> {
    match name {
        "blue" => t!("accent.blue"),
        "indigo" => t!("accent.indigo"),
        "purple" => t!("accent.purple"),
        "pink" => t!("accent.pink"),
        "red" => t!("accent.red"),
        "amber" => t!("accent.amber"),
        "green" => t!("accent.green"),
        "teal" => t!("accent.teal"),
        _ => t!("accent.graphite"),
    }
}

fn color_surface(
    color: PickerColor,
    brightness: bool,
    cx: &Context<SettingsPanel>,
) -> impl IntoElement {
    use gpui::{canvas, linear_color_stop, linear_gradient, relative};
    let bounds = Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let measured = Rc::clone(&bounds);
    let pick = move |panel: &mut SettingsPanel,
                     point: gpui::Point<gpui::Pixels>,
                     cx: &mut Context<SettingsPanel>| {
        let rect: gpui::Bounds<gpui::Pixels> = bounds.get();
        if rect.size.width <= px(0.) || rect.size.height <= px(0.) {
            return;
        }
        let x = ((point.x - rect.origin.x) / rect.size.width).clamp(0., 1.);
        let y = ((point.y - rect.origin.y) / rect.size.height).clamp(0., 1.);
        let Some(mut current) = panel.custom_accent else {
            return;
        };
        if brightness {
            current.value = x;
        } else {
            current.hue = x;
            current.saturation = 1. - y;
        }
        panel.custom_accent = Some(current);
        panel.accent_input.update(cx, |input, cx| {
            input.set_text(Accent::hex(current.rgb()), cx)
        });
        cx.notify();
    };
    let down = pick.clone();
    let gradient = |angle, from, to| {
        linear_gradient(
            angle,
            linear_color_stop(from, 0.),
            linear_color_stop(to, 1.),
        )
    };
    let id = if brightness {
        "accent-brightness"
    } else {
        "accent-spectrum"
    };
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .relative()
        .w_full()
        .h(if brightness {
            theme::s_16()
        } else {
            theme::scaled_px(168.)
        })
        .rounded(theme::r_4())
        .overflow_hidden()
        .flex()
        .when(brightness, |d| {
            d.bg(gradient(
                90.,
                gpui::black(),
                gpui::rgb(PickerColor { value: 1., ..color }.rgb()).into(),
            ))
        })
        .when(!brightness, |d| {
            d.children((0..6).map(|ix| {
                div().flex_1().h_full().bg(gradient(
                    90.,
                    PickerColor::hue_stop(ix as f32 / 6.),
                    PickerColor::hue_stop((ix + 1) as f32 / 6.),
                ))
            }))
            .child(div().absolute().inset_0().bg(gradient(
                180.,
                gpui::white().opacity(0.),
                gpui::white(),
            )))
        })
        .child(
            div()
                .absolute()
                .left(relative(if brightness { color.value } else { color.hue }))
                .top(relative(if brightness {
                    0.5
                } else {
                    1. - color.saturation
                }))
                .ml(-theme::s_6())
                .mt(-theme::s_6())
                .size(theme::s_12())
                .rounded(theme::R_FULL)
                .border_2()
                .border_color(gpui::white())
                .shadow(theme::elev_2()),
        )
        .child(
            canvas(move |rect, _, _| measured.set(rect), |_, (), _, _| {})
                .absolute()
                .inset_0()
                .size_full(),
        )
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(move |panel, e: &gpui::MouseDownEvent, _, cx| down(panel, e.position, cx)),
        )
        .on_mouse_move(cx.listener(move |panel, e: &gpui::MouseMoveEvent, _, cx| {
            if e.pressed_button == Some(gpui::MouseButton::Left) {
                pick(panel, e.position, cx);
            }
        }))
}

impl SettingsPanel {
    fn apply_accent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rgb) = Accent::parse_hex(&self.accent_input.read(cx).committed_text()) else {
            return;
        };
        let target = self.picker_target;
        set(cx, |settings| match target {
            ColorTarget::Accent if accent_color(settings.accent) != rgb => {
                settings.accent = Accent::Color(rgb)
            }
            ColorTarget::Tint if tint_color(settings) != rgb => settings.tint = Tint::Color(rgb),
            _ => {}
        });
        self.close_accent(window, cx);
    }
    pub(super) fn close_accent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(color) = self.custom_accent.take() else {
            return;
        };
        crate::motion::Leaving::start(self, color, |panel| &mut panel.accent_closing, cx);
        window.focus(&self.focus, cx);
        self.sync_accent_input(window, cx);
        cx.notify();
    }

    /// Decodes the background image card's thumbnail on a background thread whenever the image
    /// changes (Browse, the path field, the image context menu).
    pub(super) fn sync_backdrop_thumb(&mut self, cx: &mut Context<Self>) {
        let wanted = SettingsStore::global(cx)
            .read(cx)
            .settings
            .background_image
            .clone();
        if self.backdrop.as_ref().map(|t| &t.path) == wanted.as_ref() {
            return;
        }
        // Free the old thumbnail's texture, not just the reference.
        if let Some(old) = self.backdrop.take().and_then(|t| t.image) {
            crate::media::drop_image_later(old, cx);
        }
        let Some(path) = wanted else {
            return;
        };
        self.backdrop = Some(BackdropThumb {
            path: path.clone(),
            image: None,
            failed: false,
        });
        let fs = Arc::clone(&self.fs);
        let (tx, rx) = flume::bounded(1);
        let source = path.clone();
        crate::explorer::spawn_thread("backdrop-thumb", move || {
            let thumb = fs
                .read(&source, iris_core::filetype::MAX_THUMBNAIL_SOURCE)
                .ok()
                .and_then(|bytes| {
                    iris_core::thumbs::decode_thumbnail(&bytes, BACKDROP_THUMB_PX).ok()
                });
            let _ = tx.send(thumb);
        });
        cx.spawn(async move |this, cx| {
            let Ok(thumb) = rx.recv_async().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let image = thumb.and_then(crate::media::to_render_image);
                match this.backdrop.as_mut().filter(|t| t.path == path) {
                    Some(thumb) => {
                        thumb.failed = image.is_none();
                        thumb.image = image;
                    }
                    // Changed again while decoding.
                    None => {
                        if let Some(image) = image {
                            crate::media::drop_image_later(image, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A complete hex code updates the draft. Enter confirms it and Escape discards it.
    pub(super) fn on_accent_input(
        &mut self,
        input: &Entity<TextInput>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.custom_accent.is_none() {
            return;
        }
        let text = input.read(cx).committed_text();
        // While typing only accept six digits, otherwise the third digit would apply as #RGB. Shorthand needs Enter.
        let complete = text.trim().trim_start_matches('#').len() == 6;
        if (complete || *event == InputEvent::Confirm)
            && let Some(color) = Accent::parse_hex(&text)
        {
            self.custom_accent = Some(PickerColor::from_rgb(color));
        }
        cx.notify();
        if *event == InputEvent::Confirm && Accent::parse_hex(&text).is_some() {
            self.apply_accent(window, cx);
        }
        if *event == InputEvent::Cancel {
            self.close_accent(window, cx);
        }
    }

    pub(super) fn on_image_input(
        &mut self,
        input: &Entity<TextInput>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event == InputEvent::Changed {
            return;
        }
        if *event == InputEvent::Confirm {
            // Paths pasted from Explorer's "Copy as path" are quoted.
            let text = input.read(cx).committed_text();
            let text = text.trim().trim_matches('"').trim();
            let path = (!text.is_empty()).then(|| PathBuf::from(text));
            set(cx, |s| s.background_image = path);
        }
        window.focus(&self.focus, cx);
        self.sync_accent_input(window, cx);
    }

    /// Keeps the hex input in sync when the accent changes elsewhere (swatches, hue strip). Left
    /// alone while focused. Runs whenever the settings change.
    pub(super) fn sync_accent_input(&mut self, window: &Window, cx: &mut Context<Self>) {
        // Settings changed: the background image may be a new one.
        self.sync_backdrop_thumb(cx);
        // Same for the background image path, which the clear button and image context menu can change.
        let image = self.image_input.clone();
        if !image.focus_handle(cx).is_focused(window) {
            let text = SettingsStore::global(cx)
                .read(cx)
                .settings
                .background_image
                .as_ref()
                .map_or_default(|p| p.display().to_string());
            image.update(cx, |input, cx| {
                if input.text() != text {
                    input.set_text(text, cx);
                }
            });
        }
        let input = self.accent_input.clone();
        if self.custom_accent.is_some() || input.focus_handle(cx).is_focused(window) {
            return;
        }
        let text = Accent::hex(accent_color(
            SettingsStore::global(cx).read(cx).settings.accent,
        ));
        input.update(cx, |input, cx| {
            if input.text() != text {
                input.set_text(text, cx);
            }
        });
    }
}
