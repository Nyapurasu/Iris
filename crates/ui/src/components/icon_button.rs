//! Icon-only buttons: the top bar's, the small ones beside a tab or a path segment or in a field
//! (the ×), and the quiet ones next to content.

use gpui::{
    AnyView, App, ClickEvent, Div, ElementId, Pixels, Rgba, SharedString, Stateful,
    StyleRefinement, Transformation, Window, div, prelude::*, radians, svg,
};

use super::{ClickHandler, TooltipBuilder};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::keynav::KeyStop;
use crate::theme;

/// The dimensions of an icon button and the glyph centered inside it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconButtonSize {
    /// 20 px with a 12 px icon: a tab's pin and close buttons, the path bar's chevrons, the ×
    /// that clears a field or takes an item off a list.
    Small,
    /// [`theme::h_ctl_xs`] (24 px) with a 16 px icon: the sidebar's section and tab buttons.
    Compact,
    /// A small control's height (26 px) with a 16 px icon: beside content (the preview pane's
    /// title row), a bar's actions at half width.
    Medium,
    /// A full control's height with a 16 px icon: the top bar.
    #[default]
    Large,
}

impl IconButtonSize {
    /// The square's side, its corner radius and the icon's size.
    fn metrics(self) -> (Pixels, Pixels) {
        match self {
            Self::Small => (theme::s_20(), theme::icon_sm()),
            Self::Compact => (theme::h_ctl_xs(), theme::icon()),
            Self::Medium => (theme::h_ctl_sm(), theme::icon()),
            Self::Large => (theme::h_ctl(), theme::icon()),
        }
    }
}

/// A button showing only an icon. It has no text, so its `label` is what screen readers read (and
/// usually what its tooltip says).
///
/// By default it has no background until the pointer is on it (a strong wash, as the top bar's
/// buttons); [`Self::quiet`] is the lighter look of buttons beside content. Pressed, either keeps
/// the strong wash and lights its icon up to the text color.
#[derive(IntoElement)]
#[must_use]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent parts of its look and behavior, each set by its own builder"
)]
pub struct IconButton {
    id: ElementId,
    icon: Icon,
    label: SharedString,
    size: IconButtonSize,
    quiet: bool,
    accent_ink: bool,
    danger: bool,
    selected: bool,
    expanded: Option<bool>,
    disabled: bool,
    caption_passthrough: bool,
    key_stop: bool,
    turn: Option<f32>,
    icon_color: Option<Rgba>,
    selector: Option<String>,
    on_click: Option<ClickHandler>,
    tooltip: Option<TooltipBuilder>,
    refine: StyleRefinement,
}

impl IconButton {
    /// A button showing `icon`, read by screen readers as `label`.
    pub fn new(id: impl Into<ElementId>, icon: Icon, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            size: IconButtonSize::default(),
            quiet: false,
            accent_ink: false,
            danger: false,
            selected: false,
            expanded: None,
            disabled: false,
            caption_passthrough: false,
            key_stop: false,
            turn: None,
            icon_color: None,
            selector: None,
            on_click: None,
            tooltip: None,
            refine: StyleRefinement::default(),
        }
    }

    /// How big it is (a full control's height by default).
    pub fn size(mut self, size: IconButtonSize) -> Self {
        self.size = size;
        self
    }

    /// A light wash under the pointer, and the icon lights up to the text color: for buttons next
    /// to content, where the top bar's stronger wash would be heavy.
    pub fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    /// Use the theme's accent and accessible foreground for hover and press.
    pub fn accent_ink(mut self) -> Self {
        self.accent_ink = true;
        self
    }

    /// While `danger`, it deletes or removes something: its icon turns to the danger color under
    /// the pointer only, as a quiet [`super::ButtonVariant::QuietDanger`] button's text does.
    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    /// Drawn pressed: the strong wash stays and the icon takes the text color (a path bar chevron
    /// while its menu is open).
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// It opens something (a menu) that is now `open`, as screen readers are told.
    pub fn expanded(mut self, open: bool) -> Self {
        self.expanded = Some(open);
        self
    }

    /// Greyed out and inert: no hover, no click, not a Tab stop, and read as unavailable.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// A stop of the page's Tab order ([`crate::keynav`]): Space and Enter press it.
    pub fn key_stop(mut self) -> Self {
        self.key_stop = true;
        self
    }

    /// Turns the icon by `radians` (a chevron pointing down or left).
    pub fn turn(mut self, radians: f32) -> Self {
        self.turn = Some(radians);
        self
    }

    /// The icon's color at rest, instead of the muted text color (a tab's subtler buttons, a
    /// status color).
    pub fn icon_color(mut self, color: Rgba) -> Self {
        self.icon_color = Some(color);
        self
    }

    /// The debug selector tests find it by, when it isn't the id.
    pub fn selector(mut self, selector: impl Into<String>) -> Self {
        self.selector = Some(selector.into());
        self
    }

    /// What a click (or Space and Enter on a [`Self::key_stop`]) runs.
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    /// The tooltip shown while the pointer rests on it, built by the caller.
    pub fn tooltip(mut self, build: impl Fn(&mut Window, &mut App) -> AnyView + 'static) -> Self {
        self.tooltip = Some(Box::new(build));
        self
    }

    /// Let the native caption handle the pointer in this button's bounds.
    pub fn caption_passthrough(mut self, passthrough: bool) -> Self {
        self.caption_passthrough = passthrough;
        self
    }

    /// Draw the control as a div so its caller can attach keyboard and tooltip behaviors.
    pub fn into_div(self) -> Stateful<Div> {
        let Self {
            id,
            icon,
            label,
            size,
            quiet,
            accent_ink,
            danger,
            selected,
            expanded,
            disabled,
            caption_passthrough,
            key_stop,
            turn,
            icon_color,
            selector,
            on_click,
            tooltip,
            refine,
        } = self;
        let enabled = !disabled;
        let (side, icon_size) = size.metrics();
        let selector = selector.unwrap_or_else(|| id.to_string());
        let lit = if accent_ink {
            theme::on_signal()
        } else if danger {
            theme::danger()
        } else {
            theme::text()
        };
        let color = if disabled {
            theme::text_disabled()
        } else if selected {
            theme::text()
        } else {
            icon_color.unwrap_or_else(theme::text_muted)
        };
        let mut el = div()
            .id(id)
            .when(!caption_passthrough, |d| {
                d.window_control_area(gpui::WindowControlArea::Client)
            })
            .debug_selector(move || selector)
            .a11y_button(label)
            .a11y_disabled(disabled)
            .when_some(expanded, StatefulInteractiveElement::aria_expanded)
            .when(key_stop && enabled, KeyStop::key_stop)
            .text_color(color)
            .size(side)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(theme::R_FULL)
            .focus_visible(|s| s.shadow(theme::focus_ring()))
            .when(selected, |d| d.bg(theme::wash_strong()))
            .when(enabled, |d| {
                let hover = if accent_ink {
                    theme::signal()
                } else if quiet {
                    theme::wash()
                } else {
                    theme::wash_strong()
                };
                let press = if accent_ink {
                    theme::accent_pressed()
                } else {
                    theme::icon_button_pressed()
                };
                d.cursor_pointer()
                    .interaction_ink(super::button_ink(
                        hover,
                        press,
                        (accent_ink || quiet || danger).then_some((color, lit)),
                    ))
                    .when_some(on_click, |d, handler| {
                        d.on_click(move |event, window, cx| handler(event, window, cx))
                    })
            })
            .child(
                svg()
                    .path(icon.path())
                    .flex_none()
                    .size(icon_size)
                    .inherit_text_color()
                    .when_some(turn, |s, turn| {
                        s.with_transformation(Transformation::rotate(radians(turn)))
                    }),
            )
            .when_some(tooltip, |d, build| {
                d.tooltip(move |window, cx| build(window, cx))
            });
        el.style().refine(&refine);
        el
    }
}

impl Styled for IconButton {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.refine
    }
}

impl RenderOnce for IconButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.into_div()
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::components::testing::{Count, aria, click, open};

    fn counted(count: &Count, disabled: bool) -> impl Fn() -> gpui::AnyElement + 'static {
        let count = count.clone();
        move || {
            let count = count.clone();
            IconButton::new("refresh", Icon::Refresh, "Refresh")
                .disabled(disabled)
                .on_click(move |_, _, _| count.hit())
                .into_any_element()
        }
    }

    #[gpui::test]
    fn a_click_runs_the_handler(cx: &mut TestAppContext) {
        let count = Count::default();
        let cx = open(cx, counted(&count, false));
        click(cx, "refresh");
        assert_eq!(count.get(), 1);
    }

    #[gpui::test]
    fn a_disabled_icon_button_ignores_clicks(cx: &mut TestAppContext) {
        let count = Count::default();
        let cx = open(cx, counted(&count, true));
        click(cx, "refresh");
        assert_eq!(count.get(), 0);
    }

    #[gpui::test]
    fn screen_readers_read_its_label_and_whether_it_is_open(cx: &mut TestAppContext) {
        let cx = open(cx, || {
            IconButton::new("chevron", Icon::ChevronRight, "Subfolders of Users")
                .size(IconButtonSize::Small)
                .expanded(true)
                .into_any_element()
        });
        let aria = aria(cx, "Subfolders of Users");
        assert!(aria.contains("\"role\": \"Button\""), "{aria}");
        assert!(aria.contains("\"expanded\": true"), "{aria}");
    }
}
