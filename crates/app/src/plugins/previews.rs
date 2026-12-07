//! Embedded preview windows owned by the host and addressed by plugin-local requests.

use crate::plugins::delivery::RequestId;
use std::collections::BTreeMap;
use std::num::NonZeroIsize;
use std::path::{Path, PathBuf};

use crate::explorer::{EmbeddedPreview, PreviewStatusEvent};
use crate::platform::plugins::{fit_preview, on_ui_thread};
use gpui::{App, AppContext, Subscription, WindowHandle, WindowId, WindowKind, WindowOptions};
use serde_json::json;

use super::{
    Host, dispatch,
    permissions::{self, Permission},
    services::{respond, respond_error},
};

const MAX_PREVIEWS: usize = 4;

#[derive(Default)]
pub(super) struct Previews {
    next: u64,
    windows: BTreeMap<u64, Surface>,
}

pub(super) fn revoke_unapproved(cx: &mut App) {
    let denied: Vec<_> = cx
        .global::<Host>()
        .previews
        .windows
        .iter()
        .filter(|(_, surface)| {
            !permissions::allowed(&surface.plugin, Permission::EmbeddedPreview, cx)
        })
        .map(|(&id, _)| id)
        .collect();
    for id in denied {
        if let Some(surface) = cx.global_mut::<Host>().previews.windows.remove(&id) {
            remove(surface.window, cx);
        }
    }
}

struct Surface {
    plugin: String,
    parent: NonZeroIsize,
    window: WindowHandle<EmbeddedPreview>,
    _status: Subscription,
}

impl Previews {
    fn get(&self, plugin: &str, id: u64) -> Option<&Surface> {
        self.windows
            .get(&id)
            .filter(|surface| surface.plugin == plugin)
    }

    pub(super) fn closed(&mut self, window: WindowId) {
        self.windows
            .retain(|_, surface| surface.window.window_id() != window);
    }

    pub(super) fn close_all(self, cx: &mut App) {
        for surface in self.windows.into_values() {
            remove(surface.window, cx);
        }
    }
}

pub(super) fn attach(plugin: &str, id: RequestId, parent: &str, cx: &mut App) {
    let Some(parent) = parse_hwnd(parent).filter(|&hwnd| on_ui_thread(hwnd)) else {
        respond_error(plugin, id, "invalid_preview_parent", cx);
        return;
    };
    let host = cx.global::<Host>();
    if host
        .previews
        .windows
        .values()
        .any(|surface| surface.parent == parent)
    {
        respond_error(plugin, id, "preview_parent_in_use", cx);
        return;
    }
    if host.previews.windows.len() >= MAX_PREVIEWS {
        respond_error(plugin, id, "preview_busy", cx);
        return;
    }
    let Some(services) = host.services.clone() else {
        respond_error(plugin, id, "preview_unavailable", cx);
        return;
    };
    let options = WindowOptions {
        kind: WindowKind::Embedded { parent },
        titlebar: None,
        focus: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };
    let window = cx.open_window(options, |window, cx| {
        crate::workspace::apply_theme(window, cx);
        window.set_background_appearance(gpui::WindowBackgroundAppearance::Opaque);
        cx.new(|cx| EmbeddedPreview::for_plugin(services, cx))
    });
    let Ok(window) = window else {
        if let Err(error) = window {
            log::debug!("opening plugin preview: {error:#}");
        }
        respond_error(plugin, id, "preview_unavailable", cx);
        return;
    };
    let Ok(entity) = window.update(cx, |_, _, cx| cx.entity()) else {
        respond_error(plugin, id, "preview_unavailable", cx);
        return;
    };
    let previews = &mut cx.global_mut::<Host>().previews;
    previews.next += 1;
    let preview_id = previews.next;
    let owner = plugin.to_owned();
    let status = cx.subscribe(&entity, move |_, event: &PreviewStatusEvent, cx| {
        if cx.global::<Host>().previews.get(&owner, preview_id).is_some() {
            dispatch(&owner, iris_plugin_api::PREVIEW_STATUS, &json!({
                "preview_id": preview_id, "request_id": event.request_id, "status": event.status,
            }), cx);
        }
    });
    let surface = Surface {
        plugin: plugin.to_owned(),
        parent,
        window,
        _status: status,
    };
    cx.global_mut::<Host>()
        .previews
        .windows
        .insert(preview_id, surface);
    respond(plugin, id, json!({ "preview_id": preview_id }), cx);
}

pub(super) fn select(
    plugin: &str,
    id: RequestId,
    preview_id: u64,
    path: Option<String>,
    cx: &mut App,
) {
    let Some(surface) = cx.global::<Host>().previews.get(plugin, preview_id) else {
        respond_error(plugin, id, "preview_not_found", cx);
        return;
    };
    if path.as_ref().is_some_and(|path| !valid_path(path)) {
        respond_error(plugin, id, "invalid_preview_path", cx);
        return;
    }
    let path = path.map(|path| {
        if iris_core::remote::is_remote(Path::new(&path)) || !path.contains('/') {
            PathBuf::from(path)
        } else {
            PathBuf::from(path.replace('/', "\\"))
        }
    });
    let window = surface.window;
    if window
        .update(cx, |view, window, cx| {
            view.select(id.number, path, window, cx);
        })
        .is_ok()
    {
        respond(plugin, id, json!({ "accepted": true }), cx);
    } else {
        respond_error(plugin, id, "preview_not_found", cx);
    }
}

pub(super) fn resize(plugin: &str, id: RequestId, preview_id: u64, cx: &mut App) {
    let Some(surface) = cx.global::<Host>().previews.get(plugin, preview_id) else {
        respond_error(plugin, id, "preview_not_found", cx);
        return;
    };
    let (parent, window) = (surface.parent, surface.window);
    let Ok(Some(child)) = window.update(cx, |_, window, _| crate::shell::window_ref(window)) else {
        respond_error(plugin, id, "preview_not_found", cx);
        return;
    };
    let owner = plugin.to_owned();
    // SetWindowPos sends resize messages synchronously. Leave the current GPUI
    // update before touching the HWND so those callbacks can borrow the app.
    cx.spawn(async move |cx| {
        let resized = fit_preview(parent, child);
        cx.update(|cx| {
            if resized
                && cx
                    .global::<Host>()
                    .previews
                    .get(&owner, preview_id)
                    .is_some()
            {
                respond(&owner, id, json!({ "resized": true }), cx);
            } else {
                respond_error(&owner, id, "preview_not_found", cx);
            }
        });
    })
    .detach();
}

pub(super) fn close(plugin: &str, id: RequestId, preview_id: u64, cx: &mut App) {
    if cx
        .global::<Host>()
        .previews
        .get(plugin, preview_id)
        .is_none()
    {
        respond_error(plugin, id, "preview_not_found", cx);
        return;
    }
    if let Some(surface) = cx.global_mut::<Host>().previews.windows.remove(&preview_id) {
        remove(surface.window, cx);
    }
    respond(plugin, id, json!({ "closed": true }), cx);
}

fn remove(handle: WindowHandle<EmbeddedPreview>, cx: &mut App) {
    let _ = handle.update(cx, |_, window, _| window.remove_window());
}

fn parse_hwnd(value: &str) -> Option<NonZeroIsize> {
    let hex = value.strip_prefix("0x")?;
    NonZeroIsize::new(isize::from_str_radix(hex, 16).ok()?)
}

fn valid_path(value: &str) -> bool {
    let path = Path::new(value);
    !value.contains('\0') && (path.is_absolute() || iris_core::remote::is_remote(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_preview_validates_window_and_file_inputs() {
        assert_eq!(parse_hwnd("0x20").map(NonZeroIsize::get), Some(32));
        for bad in ["0x0", "0x", "1234", "0xffffffffffffffffffff"] {
            assert!(parse_hwnd(bad).is_none(), "{bad}");
        }
        assert!(valid_path(r"C:\work\item.txt"));
        assert!(valid_path("sftp://example.test/home/document.txt"));
        assert!(!valid_path("item.txt"));
        assert!(!valid_path("C:/work/item.txt\0"));
    }
}
