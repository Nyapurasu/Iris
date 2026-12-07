//! On-demand bitmaps for native plugins. All I/O and pixel copying run off the UI thread.

use crate::plugins::delivery::RequestId;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use gpui::{App, AsyncApp, RenderImage, Task};
use iris_plugin_api as api;
use iris_plugin_api::request::media::{Kind, Request, Target};

use crate::explorer::Services;
use crate::media::{
    MediaKey, MediaKind, MediaStore, PluginCache, SYSTEM_ICON_SIZE, to_render_image,
};
use crate::settings::GlobalSettings;

use super::{
    Host,
    limits::{self, Budget, Deadline, Permit},
    permissions::{self, Permission},
    services::respond_error,
};

pub(super) struct Jobs {
    active: BTreeMap<(String, u64), Task<()>>,
    work: Budget,
    helpers: Budget,
}

impl Default for Jobs {
    fn default() -> Self {
        Self {
            active: BTreeMap::new(),
            work: Budget::new(MAX_JOBS_PER_PLUGIN, MAX_JOBS),
            helpers: Budget::new(1, 2),
        }
    }
}

impl Jobs {
    pub(super) fn clear(&mut self) {
        self.active.clear();
    }

    pub(super) fn cancel_plugin(&mut self, plugin: &str) {
        self.active.retain(|(owner, _), _| owner != plugin);
    }
}

pub(super) fn settings_changed(cx: &mut App) {
    let revoked: Vec<_> = cx
        .global::<Host>()
        .media_jobs
        .active
        .keys()
        .filter(|(plugin, _)| !permissions::allowed(plugin, Permission::FileMedia, cx))
        .cloned()
        .collect();
    let jobs = &mut cx.global_mut::<Host>().media_jobs.active;
    for job in revoked {
        jobs.remove(&job);
    }
}

const MAX_SIDE: u32 = 256;
const MAX_JOBS: usize = 4;
const MAX_JOBS_PER_PLUGIN: usize = 3;

fn valid(request: &Request) -> bool {
    (1..=MAX_SIDE).contains(&request.size)
        && match &request.target {
            Target::Path { path } => {
                !path.contains('\0')
                    && (std::path::Path::new(path).is_absolute()
                        || iris_core::remote::is_remote(std::path::Path::new(path)))
            }
            Target::Shell { name } => {
                matches!(request.kind, Kind::Icon)
                    && !name.contains('\0')
                    && name
                        .get(..6)
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("shell:"))
                    && name.len() > 6
            }
        }
}

fn key(
    request: Request,
    services: &Services,
    network_thumbnails: bool,
) -> Result<MediaKey, &'static str> {
    let size = request.size;
    let path = match request.target {
        Target::Path { path } => {
            if iris_core::remote::is_remote(std::path::Path::new(&path)) || !path.contains('/') {
                PathBuf::from(path)
            } else {
                // The Windows shell parsing API needs native separators.
                PathBuf::from(path.replace('/', "\\"))
            }
        }
        Target::Shell { name } => {
            return Ok(MediaKey::plugin_icon(
                name.into(),
                None,
                size.min(SYSTEM_ICON_SIZE),
            ));
        }
    };
    if !network_thumbnails && !services.shell.is_local_disk(&path) {
        return Err("media_policy");
    }
    let Ok(entry) = services.fs.stat(&path) else {
        return Err("media_unavailable");
    };
    if entry.is_cloud_placeholder() {
        return Err("media_placeholder");
    }
    match request.kind {
        Kind::Icon => Ok(MediaKey::plugin_icon(
            path,
            Some(&entry),
            size.min(SYSTEM_ICON_SIZE),
        )),
        Kind::Thumbnail => {
            let size = iris_core::thumbs::source_size(size as f32, 1.);
            MediaKey::picture_at(path, &entry, size).ok_or("media_unsupported")
        }
    }
}

pub(super) fn request(
    plugin: &str,
    id: RequestId,
    request: Request,
    deadline: Deadline,
    cx: &mut App,
) {
    if !valid(&request) {
        respond_error(plugin, id, "invalid_media", cx);
        return;
    }
    let host = cx.global::<Host>();
    let Some(services) = host.services.clone() else {
        respond_error(plugin, id, "media_unavailable", cx);
        return;
    };
    let job = (plugin.to_owned(), id.number);
    if host.media_jobs.active.contains_key(&job) {
        respond_error(plugin, id, "duplicate_request", cx);
        return;
    }
    let plugin_key = Arc::from(plugin);
    let Some(permit) = host.media_jobs.work.try_reserve(&plugin_key, 1) else {
        respond_error(plugin, id, "media_busy", cx);
        return;
    };
    let work = Work {
        permit: Arc::new(permit),
        helpers: host.media_jobs.helpers.clone(),
        plugin: plugin_key,
        deadline,
    };
    let network_thumbnails = cx
        .global::<GlobalSettings>()
        .0
        .read(cx)
        .settings
        .network_thumbnails;
    let owner = job.clone();
    let task = cx.spawn(async move |cx| {
        let timer = cx
            .background_executor()
            .timer(deadline.remaining(Instant::now()));
        let result = limits::before_timeout(
            bitmap_response(id.number, request, services, network_thumbnails, work, cx),
            timer,
        )
        .await
        .unwrap_or(Err("deadline_exceeded"));
        cx.update(|cx| {
            if cx
                .global_mut::<Host>()
                .media_jobs
                .active
                .remove(&owner)
                .is_none()
            {
                return;
            }
            if !permissions::allowed(&owner.0, Permission::FileMedia, cx) {
                respond_error(&owner.0, id, "permission_denied", cx);
                return;
            }
            match result {
                Ok(bytes) => {
                    super::services::send_reply(
                        &owner.0,
                        id,
                        api::MEDIA_RESPONSE,
                        &bytes,
                        super::delivery::FollowUp::None,
                        cx,
                    );
                }
                Err(error) => respond_error(&owner.0, id, error, cx),
            }
        });
    });
    cx.global_mut::<Host>().media_jobs.active.insert(job, task);
}

struct Work {
    permit: Arc<Permit>,
    helpers: Budget,
    plugin: Arc<str>,
    deadline: Deadline,
}

async fn bitmap_response(
    id: u64,
    request: Request,
    services: Services,
    network_thumbnails: bool,
    work: Work,
    cx: &mut AsyncApp,
) -> Result<Vec<u8>, &'static str> {
    let metadata_permit = Arc::clone(&work.permit);
    let (key, services) = cx
        .background_executor()
        .spawn(async move {
            let _permit = metadata_permit;
            Ok::<_, &'static str>((key(request, &services, network_thumbnails)?, services))
        })
        .await?;
    let cached = cx.update(|cx| MediaStore::cached_for_plugin(&key, cx));
    let from_cache = !matches!(cached, PluginCache::Miss);
    let (cancel, cancelled) = flume::bounded::<()>(0);
    let (bytes, key, image) = cx
        .background_executor()
        .spawn(async move {
            let _permit = work.permit;
            let image = match cached {
                PluginCache::Image(image) => image,
                PluginCache::Unavailable => return Err("media_unavailable"),
                PluginCache::Miss => {
                    let helper = matches!(key.kind, MediaKind::ShellThumbnail | MediaKind::Pdf);
                    let _helper_permit = if helper {
                        Some(
                            work.helpers
                                .try_reserve(&work.plugin, 1)
                                .ok_or("media_busy")?,
                        )
                    } else {
                        None
                    };
                    let Ok(thumb) =
                        key.load_for_plugin(&services, work.deadline.instant(), &cancelled)
                    else {
                        if work.deadline.remaining(Instant::now()).is_zero() {
                            return Err("deadline_exceeded");
                        }
                        return Err("media_unavailable");
                    };
                    thumb.and_then(to_render_image).ok_or("media_unavailable")?
                }
            };
            let bytes = packet(id, &image).ok_or("media_unavailable")?;
            Ok::<_, &'static str>((bytes, key, image))
        })
        .await?;
    drop(cancel);
    if !from_cache {
        cx.update(|cx| {
            if !cx.windows().is_empty() {
                MediaStore::remember_for_plugin(key, image, cx);
            }
        });
    }
    Ok(bytes)
}

fn packet(id: u64, image: &RenderImage) -> Option<Vec<u8>> {
    let pixels = image.as_bytes(0)?;
    let size = image.size(0);
    let width = u32::try_from(size.width.0).ok()?;
    let height = u32::try_from(size.height.0).ok()?;
    if !(1..=MAX_SIDE).contains(&width)
        || !(1..=MAX_SIDE).contains(&height)
        || pixels.len() != (width * height * 4) as usize
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(api::MEDIA_HEADER_BYTES + pixels.len());
    bytes.extend_from_slice(&id.to_le_bytes());
    bytes.extend_from_slice(&width.to_le_bytes());
    bytes.extend_from_slice(&height.to_le_bytes());
    bytes.extend_from_slice(pixels);
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn media_request_accepts_only_explicit_targets() {
        let validates = |kind, target, size| {
            valid(
                &serde_json::from_value::<Request>(
                    json!({ "kind": kind, "target": target, "size": size }),
                )
                .unwrap(),
            )
        };
        assert!(validates(
            "icon",
            json!({"kind":"shell", "name":"shell:AppsFolder"}),
            32
        ));
        assert!(validates(
            "thumbnail",
            json!({"kind":"path", "path":r"C:\data\cover.png"}),
            192
        ));
        assert!(!validates(
            "thumbnail",
            json!({"kind":"shell", "name":"shell:AppsFolder"}),
            32
        ));
        assert!(!validates(
            "icon",
            json!({"kind":"path", "path":"relative.png"}),
            32
        ));
        assert!(!validates(
            "icon",
            json!({"kind":"path", "path":r"C:\data\cover.png"}),
            0
        ));
    }

    #[test]
    fn media_response_preserves_bgra_pixels_and_request_id() {
        let image = to_render_image(iris_core::thumbs::Thumbnail {
            width: 2,
            height: 1,
            rgba: vec![10, 20, 30, 40, 50, 60, 70, 80],
        })
        .unwrap();
        let bytes = packet(17, &image).unwrap();
        let bitmap = api::MediaResponse::decode(&bytes).unwrap();
        assert_eq!((bitmap.id, bitmap.width, bitmap.height), (17, 2, 1));
        assert_eq!(bitmap.pixels, [30, 20, 10, 40, 70, 60, 50, 80]);
        assert!(api::MediaResponse::decode(&bytes[..bytes.len() - 1]).is_none());
    }
}
