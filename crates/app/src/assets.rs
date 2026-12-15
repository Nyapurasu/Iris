//! The icons, from iris-ui, using cached Windows system icons for file and place icons.

use gpui::{AnyElement, Hsla, IntoElement, Pixels, Styled, svg};
pub(crate) use iris_ui::assets::{Assets, Icon, RING_TRACK, ring_arc};

/// Renders a Windows stock icon for folder/drive/known-place roles, or a monochrome line UI icon
/// in `color` for action/control glyphs.
pub(crate) fn tinted(icon: Icon, size: Pixels, color: impl Into<Hsla>) -> AnyElement {
    if matches!(
        icon,
        Icon::Folder
            | Icon::Drive
            | Icon::NetDrive
            | Icon::KfHome
            | Icon::KfUser
            | Icon::KfDesktop
            | Icon::KfDownload
            | Icon::KfDocuments
            | Icon::KfPictures
            | Icon::KfMusic
            | Icon::KfVideos
            | Icon::Cloud
    ) {
        return crate::media::stock_place_icon(icon, size).map_or_else(
            || crate::media::icon_placeholder(size),
            |image| crate::media::icon_element(image, size),
        );
    }
    svg()
        .path(icon.path())
        .size(size)
        .flex_none()
        .text_color(color)
        .into_any_element()
}
