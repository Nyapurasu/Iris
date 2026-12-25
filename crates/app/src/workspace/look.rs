//! The window's look: light or dark, accent, tint, material and the other appearance settings,
//! applied from settings and the system.

use gpui::{App, Context, Window, WindowAppearance};

use super::Workspace;
use crate::explorer::Explorer;
use crate::settings::SettingsStore;
use crate::theme;

/// Actual accent color for the setting; `None` is the default Iris Purple.
pub(crate) fn chosen_accent(accent: crate::settings::Accent) -> Option<u32> {
    match accent {
        crate::settings::Accent::IrisPurple => None,
        // Fall back to the default if the system color cannot be read.
        crate::settings::Accent::Windows => crate::platform::sys::system_accent(),
        crate::settings::Accent::Color(color) => Some(color),
    }
}

pub(crate) fn effective_material(material: crate::settings::Material) -> crate::settings::Material {
    if theme::mica_available() {
        material
    } else {
        crate::settings::Material::Solid
    }
}

pub(crate) fn resolved_dark(
    mode: crate::settings::ThemeMode,
    appearance: WindowAppearance,
) -> bool {
    match std::env::var("ARKE_THEME").as_deref() {
        Ok("light") => false,
        Ok("dark") => true,
        _ => match mode {
            crate::settings::ThemeMode::Light => false,
            crate::settings::ThemeMode::Dark => true,
            crate::settings::ThemeMode::System => crate::platform::sys::desktop_user_light_theme()
                .map_or_else(|| is_dark(appearance), |light| !light),
        },
    }
}

/// Applies light/dark mode and accent. Mode priority: ARKE_THEME, then settings, then system.
/// With Mica the window frame follows too, so Mica picks up the same color.
pub(crate) fn apply_theme(window: &mut Window, cx: &mut App) {
    apply_window_theme(window, false, cx);
}

pub(crate) fn apply_launcher_theme(window: &mut Window, cx: &mut App) {
    apply_window_theme(window, true, cx);
}

fn apply_window_theme(window: &mut Window, launcher: bool, cx: &mut App) {
    let look = SettingsStore::global(cx).read(cx).settings.clone();
    crate::motion::set_preference(look.animations, cx);
    let accent = chosen_accent(look.accent);
    let chosen = match look.theme {
        crate::settings::ThemeMode::Light => Some(false),
        crate::settings::ThemeMode::Dark => Some(true),
        crate::settings::ThemeMode::System => None,
    };
    // Run as another account than the desktop's, "System" is the desktop's (#1118).
    let dark = chosen
        .or_else(|| crate::platform::sys::desktop_user_light_theme().map(|light| !light))
        .unwrap_or_else(|| is_dark(window.appearance()));
    // First: whether there is a material depends on both, and the accent and tint are worked out
    // against the dark palette.
    if dark != theme::is_dark() {
        theme::set_dark(dark);
        window.refresh();
    }
    theme::set_dark_style(dark_style(look.dark_shade));
    theme::set_sidebar_collapsed(look.sidebar_is_collapsed());
    theme::set_accent(accent);
    theme::set_tint(
        match look.tint {
            crate::settings::Tint::None | crate::settings::Tint::Paper => None,
            crate::settings::Tint::Accent => Some(accent.unwrap_or(theme::IRIS_ACCENT)),
            crate::settings::Tint::Color(color) => Some(color),
        },
        look.tint_strength,
    );
    // The sidebar and top bar in the file list's color (#576).
    theme::set_frame_paper(if look.tint == crate::settings::Tint::Paper {
        look.tint_strength
    } else {
        0
    });
    crate::prefs::apply(&look, cx);
    theme::set_font(&look.font);
    theme::set_text_preferences(
        if look.system_text {
            crate::platform::sys::system_text_scale()
        } else {
            100
        },
        look.font_weight,
    );
    theme::set_scale(look.ui_scale);
    theme::set_sidebar_base(look.sidebar_width);
    theme::set_density(look.density);
    theme::set_backdrop(look.background_image.clone().map(|path| {
        (
            path,
            f32::from(look.background_opacity.clamp(5, 100)) / 100.,
        )
    }));
    // Material follows the setting; machines without Mica always get solid (Acrylic included).
    let material = effective_material(look.material);
    theme::set_mica(material != crate::settings::Material::Solid);
    theme::set_acrylic(material == crate::settings::Material::Acrylic);
    window.set_background_appearance(match material {
        crate::settings::Material::Mica => gpui::WindowBackgroundAppearance::MicaBackdrop,
        crate::settings::Material::MicaAlt => gpui::WindowBackgroundAppearance::MicaAltBackdrop,
        crate::settings::Material::Acrylic if launcher => gpui::WindowBackgroundAppearance::Blurred,
        crate::settings::Material::Acrylic => gpui::WindowBackgroundAppearance::AcrylicBackdrop,
        crate::settings::Material::Solid => gpui::WindowBackgroundAppearance::Opaque,
    });
    let dark = resolved_dark(look.theme, window.appearance());
    if dark != theme::is_dark() {
        theme::set_dark(dark);
        window.refresh();
    }
    if theme::mica()
        && let Some(hwnd) = Explorer::owner_from(window)
    {
        crate::platform::sys::set_dark_frame(hwnd, dark);
    }
}

const fn is_dark(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

impl Workspace {
    /// Applies the configured mode and accent, and repaints everything if it differs from what this
    /// window last drew. The look is app-wide, so another window may have applied it first.
    pub(super) fn sync_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        apply_theme(window, cx);
        let look = theme::look();
        if look != self.look_seen {
            self.look_seen = look;
            window.refresh();
        }
    }
}

pub(super) const fn dark_style(shade: crate::settings::DarkShade) -> theme::DarkStyle {
    use crate::settings::DarkShade;
    match shade {
        DarkShade::Black => theme::DarkStyle::Black,
        DarkShade::Gray => theme::DarkStyle::Gray,
        DarkShade::Pure => theme::DarkStyle::Pure,
    }
}
