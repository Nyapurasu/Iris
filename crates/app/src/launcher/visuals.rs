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

pub(super) struct Visuals {
    media: Entity<MediaStore>,
    entries: HashMap<PathBuf, Option<Entry>>,
    loader: Loader<PathBuf>,
    _observer: Subscription,
}

impl Visuals {
    pub(super) fn new(cx: &mut Context<Launcher>) -> Option<Self> {
        let services = cx.try_global::<LauncherServices>()?.0.clone();
        let media = MediaStore::global(&services, cx);
        let observer = cx.observe(&media, |_, _, cx| cx.notify());
        let (tx, rx) = flume::unbounded();
        let loader = Loader::new("launcher-metadata", 2, move |path: &PathBuf| {
            let _ = tx.send((path.clone(), services.fs.stat(path).ok()));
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
    pub(super) fn drawing(&self, window: &Window, cx: &mut Context<Launcher>) {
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
        cx: &mut Context<Launcher>,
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
            let mut keys =
                media_keys_for_row(row, side, px, entry, network, |p| m.media_allowed(p));
            if let Target::App(_) = &row.target {
                let fallback = MediaKey::resource_icon(system32().join("imageres.dll"), -15, px);
                if !keys.contains(&fallback) {
                    keys.push(fallback);
                }
            }
            if let Target::File(path) = &row.target {
                let logical = f32::from(edge);
                let scale = window.scale_factor();
                let (fallback, exact) = if let Some(entry) = entry {
                    MediaKey::windows_entry(entry, || path.clone(), logical, scale)
                } else if row.is_folder() {
                    MediaKey::windows_place(path, Icon::Folder, logical, scale)
                } else {
                    let ext = path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .unwrap_or_default();
                    (MediaKey::windows_type(ext, logical, scale), None)
                };
                // The preview may have a Windows preview handler's icon even where the file
                // itself has no thumbnail. Keep that art ahead of the generic association.
                let handler = if side && !row.is_folder() {
                    path.extension()
                        .and_then(|ext| ext.to_str())
                        .map(|ext| MediaKey::handler_icon(ext, px))
                } else {
                    None
                };
                keys.retain(|key| key.kind.is_picture() || Some(key) == handler.as_ref());
                keys.extend(exact.into_iter().chain([fallback]));
            }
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

fn system_root() -> PathBuf {
    std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
}

fn system32() -> PathBuf {
    system_root().join("System32")
}

pub(super) fn media_keys_for_row(
    row: &Row,
    side: bool,
    px: u32,
    entry: Option<&Entry>,
    network_thumbnails: bool,
    media_allowed: impl FnOnce(&Path) -> bool,
) -> Vec<MediaKey> {
    let sys_exe = |name: &str| vec![MediaKey::shell_icon(system32().join(name), px)];
    let sys_res =
        |name: &str, id: i32| vec![MediaKey::resource_icon(system32().join(name), id, px)];
    match &row.target {
        Target::App(app) => vec![MediaKey::shell_icon(
            if Path::new(app).is_absolute() {
                PathBuf::from(app)
            } else {
                PathBuf::from(format!(r"shell:AppsFolder\{app}"))
            },
            px,
        )],
        Target::System("taskmgr") => sys_exe("Taskmgr.exe"),
        Target::System("control") => sys_exe("control.exe"),
        Target::System("cmd") => sys_exe("cmd.exe"),
        Target::System("powershell") => sys_exe(r"WindowsPowerShell\v1.0\powershell.exe"),
        Target::System("regedit") => {
            vec![MediaKey::shell_icon(system_root().join("regedit.exe"), px)]
        }
        Target::System("recycle") => {
            vec![MediaKey::shell_icon(
                PathBuf::from("shell:RecycleBinFolder"),
                px,
            )]
        }
        Target::System("settings") => vec![
            MediaKey::shell_icon(
                PathBuf::from(
                    r"shell:AppsFolder\windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
                ),
                px,
            ),
            MediaKey::resource_icon(system32().join("imageres.dll"), -109, px),
        ],
        Target::System("devmgmt") => sys_res("devmgr.dll", -201),
        Target::System("services") => sys_res("filemgmt.dll", -237),
        Target::System("display") => sys_res("Display.dll", -1),
        Target::System("network") => sys_res("netcenter.dll", -1),
        Target::System("sound") => sys_res("SndVol.exe", -101),
        Target::System("bluetooth") => sys_res("bthprops.cpl", -101),
        Target::System("appsfeatures") => sys_res("appwiz.cpl", -1500),
        Target::System("update") => sys_res("shell32.dll", -16739),
        Target::System("personalization") => sys_res("themecpl.dll", -1),
        Target::System("privacy") => sys_res("wscui.cpl", -5000),
        Target::System("storage") => sys_res("imageres.dll", -30),
        Target::System("time") => sys_res("timedate.cpl", -50),
        Target::System("power") => sys_res("powercpl.dll", -1),
        Target::System("lock" | "sleep" | "hibernate" | "signout" | "restart" | "shutdown") => {
            Vec::new()
        }
        Target::System(_) => sys_res("imageres.dll", -109),
        Target::SearchSettings => sys_res("shell32.dll", -23),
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
                let handler = MediaKey::handler_icon(ext, px);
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
        Target::File(_) => Vec::new(),
    }
}

impl Row {
    pub(super) fn is_folder(&self) -> bool {
        self.file.is_some_and(|f| f.folder)
    }
    pub(super) fn category(&self) -> String {
        match &self.target {
            Target::File(_) if self.is_folder() => t!("filter.type_folder").into_owned(),
            Target::File(path) => path
                .extension()
                .and_then(|e| e.to_str())
                .filter(|e| !e.is_empty())
                .map_or_else(
                    || t!("launcher.file").into_owned(),
                    |e| format!("{} · {}", t!("launcher.file"), e.to_uppercase()),
                ),
            Target::App(_) => t!("launcher.app").into_owned(),
            Target::System(_) => t!("launcher.system").into_owned(),
            Target::SearchSettings => t!("launcher.settings").into_owned(),
        }
    }
    pub(super) fn fallback(&self, edge: gpui::Pixels) -> gpui::AnyElement {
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
        let icon = match self.target {
            Target::System("shutdown" | "power") => Icon::Power,
            Target::System("restart") => Icon::Refresh,
            Target::System("sleep") => Icon::Moon,
            Target::System("hibernate") => Icon::Hibernate,
            Target::System("lock") => Icon::Lock,
            Target::System("signout") => Icon::SignOut,
            Target::System("network") => Icon::Globe,
            Target::System("display") => Icon::Window,
            Target::System("taskmgr") => Icon::History,
            Target::System("privacy") => Icon::EyeOff,
            Target::System("bluetooth") => Icon::Bolt,
            Target::System("update") => Icon::Update,
            Target::System("personalization") => Icon::Theme,
            Target::System("storage") => Icon::Drive,
            Target::System("time") => Icon::Clock,
            Target::System("cmd" | "powershell") => Icon::Terminal,
            Target::System("appsfeatures") | Target::App(_) => Icon::WindowStart,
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
