use super::*;
use crate::media::{MediaKey, MediaStore};
use iris_core::{
    Entry,
    filetype::{
        FileKind, can_thumbnail, can_video_thumbnail, kind_for_extension, wants_system_icon,
    },
    loader::Loader,
};
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

fn shell_icon(path: PathBuf, px: u32) -> MediaKey {
    MediaKey::plugin_icon(path, None, px)
}

pub(super) struct Visuals {
    media: Entity<MediaStore>,
    entries: HashMap<PathBuf, Option<Entry>>,
    loader: Loader<PathBuf>,
    _observer: Subscription,
}

impl Visuals {
    pub(super) fn new(cx: &mut Context<Popup>) -> Option<Self> {
        let services = services(cx)?;
        let network = SettingsStore::global(cx)
            .read(cx)
            .settings
            .network_thumbnails;
        let media = MediaStore::global(&services, cx);
        let observer = cx.observe(&media, |_, _, cx| cx.notify());
        let (tx, rx) = flume::unbounded();
        let loader = Loader::new("popup-metadata", 2, move |path: &PathBuf| {
            let entry = if network || services.shell.is_local_disk(path) {
                services.fs.stat(path).ok()
            } else {
                None
            };
            let _ = tx.send((path.clone(), entry));
        });
        cx.spawn(async move |this, cx| {
            while let Ok((path, entry)) = rx.recv_async().await {
                if this
                    .update(cx, |v, cx| {
                        if let Some(visuals) = &mut v.visuals {
                            visuals.loader.acknowledge(&path);
                            visuals.entries.insert(path, entry);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Some(Self {
            media,
            entries: HashMap::new(),
            loader,
            _observer: observer,
        })
    }
    pub(super) fn entry(&self, path: &Path) -> Option<&Entry> {
        self.entries.get(path)?.as_ref()
    }
    pub(super) fn drawing(&self, window: &Window, cx: &mut Context<Popup>) {
        let id = cx.entity_id();
        self.media.update(cx, |m, cx| {
            m.drawing(window.window_handle().window_id(), id, cx);
        });
    }
    pub(super) fn metadata(&mut self, rows: &[Arc<Row>], visible: Range<usize>, selected: usize) {
        let paths = std::iter::once(selected)
            .chain(visible.filter(|i| *i != selected))
            .filter_map(|i| match &rows.get(i)?.target {
                Target::File(p) => Some(p),
                _ => None,
            })
            .collect::<Vec<_>>();
        if self.entries.len() > 128 {
            self.entries.retain(|p, _| paths.contains(&p));
        }
        self.loader.set_wanted(
            paths
                .into_iter()
                .filter(|p| !self.entries.contains_key(*p))
                .cloned()
                .collect(),
        );
    }
    pub(super) fn image(
        &self,
        row: &Row,
        side: bool,
        edge: gpui::Pixels,
        window: &Window,
        cx: &mut Context<Popup>,
    ) -> Option<Arc<gpui::RenderImage>> {
        let id = cx.entity_id();
        let px = crate::media::icon_source_px(edge.into(), window.scale_factor());
        let network = SettingsStore::global(cx)
            .read(cx)
            .settings
            .network_thumbnails;
        let entry = match &row.target {
            Target::File(p) => self.entry(p),
            _ => None,
        };
        self.media.update(cx, |m, cx| {
            let keys = media_keys_for_row(row, side, px, entry, network, |p| m.media_allowed(p));
            if keys.is_empty() {
                return None;
            }
            let img = keys.iter().find_map(|k| m.get_or_nearby(k));
            if side {
                m.want_side(id, keys, cx);
            } else {
                m.want(id, keys, cx);
            }
            img
        })
    }
}

pub(super) fn media_keys_for_row(
    row: &Row,
    side: bool,
    px: u32,
    entry: Option<&Entry>,
    network_thumbnails: bool,
    media_allowed: impl FnOnce(&Path) -> bool,
) -> Vec<MediaKey> {
    match &row.target {
        Target::App(app) => vec![shell_icon(
            if Path::new(app).is_absolute() {
                PathBuf::from(app)
            } else {
                PathBuf::from(format!(r"shell:AppsFolder\{app}"))
            },
            px,
        )],
        Target::File(p) if !row.is_folder() => {
            let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");
            let mut keys = vec![];
            if side {
                if let Some(entry) = entry {
                    if (can_thumbnail(entry) || can_video_thumbnail(entry))
                        && (media_allowed(p) || network_thumbnails)
                        && let Some(key) = MediaKey::at(p.clone(), entry, Some(192))
                    {
                        keys.push(key.with_icon_px(px));
                    } else if wants_system_icon(entry)
                        && let Some(key) = MediaKey::at(p.clone(), entry, None)
                    {
                        keys.push(key.with_icon_px(px));
                    }
                }
                let handler = shell_icon(
                    PathBuf::from(format!("*handler.{}", ext.to_lowercase())),
                    px,
                );
                if !keys.contains(&handler) {
                    keys.push(handler);
                }
            } else if let Some(entry) = entry
                && (media_allowed(p) || network_thumbnails)
                && let Some(key) = MediaKey::at(p.clone(), entry, Some(96))
            {
                keys.push(key.with_icon_px(px));
            }
            let fallback = MediaKey::associated_icon(ext, px);
            if !keys.contains(&fallback) {
                keys.push(fallback);
            }
            keys
        }
        _ => Vec::new(),
    }
}

use super::RowDisplay;
impl RowDisplay for Row {
    fn is_folder(&self) -> bool {
        self.file.is_some_and(|f| f.folder)
    }
    fn category(&self) -> String {
        match &self.target {
            Target::File(_) if self.is_folder() => t!("filter.type_folder").into_owned(),
            Target::File(path) => path
                .extension()
                .and_then(|e| e.to_str())
                .filter(|e| !e.is_empty())
                .map_or_else(
                    || t!("plugins.popup_file").into_owned(),
                    |e| format!("{} · {}", t!("plugins.popup_file"), e.to_uppercase()),
                ),
            _ => self.detail.clone(),
        }
    }
    fn fallback(&self, edge: gpui::Pixels) -> gpui::AnyElement {
        if let Target::File(path) = &self.target {
            let kind = if self.is_folder() {
                FileKind::Folder
            } else {
                kind_for_extension(
                    &path
                        .extension()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_lowercase(),
                )
            };
            return crate::explorer::kind_icon(kind, edge);
        }
        let icon = match &self.target {
            Target::App(_) => Icon::WindowStart,
            Target::System(action) => match action.as_str() {
                "shutdown" | "restart" | "sleep" | "hibernate" | "power" => Icon::Power,
                "signout" => Icon::External,
                "network" => Icon::Globe,
                "display" => Icon::Window,
                "taskmgr" => Icon::History,
                "lock" | "privacy" => Icon::EyeOff,
                "bluetooth" => Icon::Bolt,
                "update" => Icon::Update,
                "personalization" => Icon::Theme,
                "storage" => Icon::Drive,
                "time" => Icon::Clock,
                "cmd" | "powershell" => Icon::Terminal,
                "appsfeatures" => Icon::WindowStart,
                _ => Icon::Settings,
            },
            _ => Icon::Settings,
        };
        svg()
            .path(icon.path())
            .size(edge)
            .flex_none()
            .text_color(theme::signal())
            .into_any_element()
    }
}
