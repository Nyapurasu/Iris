//! A standalone, read-only view of the Explorer preview.

use gpui::{App, EventEmitter, Render, ScrollHandle, Subscription, Task};
#[cfg(feature = "plugins")]
use iris_core::filetype::{FileKind, file_kind};

use super::*;
use crate::explorer::Services;

// An abandoned selection may still be doing synchronous I/O. Its worker
// retains a permit until the read actually finishes.
static READS: async_lock::Semaphore = async_lock::Semaphore::new(2);

#[derive(Clone, Copy)]
enum SelectionMode {
    Explicit,
    #[cfg(feature = "plugins")]
    Plugin,
    Popup,
}

impl SelectionMode {
    const fn delay(self) -> Duration {
        if cfg!(test) {
            return Duration::ZERO;
        }
        match self {
            Self::Explicit => Duration::from_millis(35),
            #[cfg(feature = "plugins")]
            Self::Plugin => Duration::from_millis(35),
            Self::Popup => Duration::from_millis(20),
        }
    }

    const fn local_only(self, network_thumbnails: bool) -> bool {
        !network_thumbnails
            && match self {
                Self::Explicit => false,
                #[cfg(feature = "plugins")]
                Self::Plugin => true,
                Self::Popup => true,
            }
    }

    #[cfg(feature = "plugins")]
    const fn plugin(self) -> bool {
        !matches!(self, Self::Explicit)
    }
}

pub(crate) struct PreviewStatusEvent {
    pub(crate) request_id: u64,
    pub(crate) status: &'static str,
}

struct ReadPreview {
    path: PathBuf,
    entry: Entry,
    data: Option<PreviewData>,
}

impl ReadPreview {
    fn read(
        services: &Services,
        path: PathBuf,
        mode: SelectionMode,
        show_hidden: bool,
        network_thumbnails: bool,
        target: (u32, u32),
        svg: &gpui::SvgRenderer,
    ) -> Option<Self> {
        if mode.local_only(network_thumbnails) && !services.shell.is_local_disk(&path) {
            return None;
        }
        let entry = services.fs.stat(&path).ok()?;
        let data = (!entry.is_cloud_placeholder()).then(|| {
            #[cfg(feature = "plugins")]
            if mode.plugin()
                && entry.size > iris_core::filetype::MAX_THUMBNAIL_SOURCE
                && !matches!(
                    file_kind(&entry),
                    FileKind::Text | FileKind::Code | FileKind::Video | FileKind::Audio
                )
            {
                return PreviewData::Nothing;
            }
            load::load(
                services.fs.as_ref(),
                services.shell.as_ref(),
                &path,
                &entry,
                show_hidden,
                iris_core::SortSpec::default(),
                target,
                svg,
            )
        });
        Some(Self { path, entry, data })
    }
}

pub(crate) struct EmbeddedPreview {
    services: Services,
    mode: SelectionMode,
    preview: Option<Preview>,
    missing: bool,
    scroll: ScrollHandle,
    bars: office::SheetBars,
    load: Option<Task<()>>,
    _release: Subscription,
}

impl EventEmitter<PreviewStatusEvent> for EmbeddedPreview {}

impl EmbeddedPreview {
    pub(crate) fn active(&self) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|preview| !matches!(preview.body, PreviewBody::Cloud))
    }

    pub(crate) fn new(services: Services, cx: &mut Context<Self>) -> Self {
        Self {
            services,
            mode: SelectionMode::Explicit,
            preview: None,
            missing: false,
            scroll: ScrollHandle::new(),
            bars: (Rc::default(), Rc::default()),
            load: None,
            _release: cx.on_release(Self::release_selection),
        }
    }

    pub(crate) fn for_popup(services: Services, cx: &mut Context<Self>) -> Self {
        let mut preview = Self::new(services, cx);
        preview.mode = SelectionMode::Popup;
        preview
    }

    #[cfg(feature = "plugins")]
    pub(crate) fn for_plugin(services: Services, cx: &mut Context<Self>) -> Self {
        let mut preview = Self::new(services, cx);
        preview.mode = SelectionMode::Plugin;
        preview
    }

    pub(crate) fn select(
        &mut self,
        request_id: u64,
        path: Option<PathBuf>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.release_selection(cx);
        self.scroll = ScrollHandle::new();
        self.bars = (Rc::default(), Rc::default());
        if let Some(path) = path {
            let viewport = window.viewport_size();
            let scale = window.scale_factor();
            let physical =
                |side: Pixels| (f32::from(side) * scale).round().clamp(64., 1600.) as u32;
            self.load = Some(self.load_selection(
                request_id,
                path,
                (physical(viewport.width), physical(viewport.height)),
                cx,
            ));
        } else {
            cx.emit(PreviewStatusEvent {
                request_id,
                status: "cleared",
            });
        }
        cx.notify();
    }

    fn load_selection(
        &self,
        request_id: u64,
        path: PathBuf,
        target: (u32, u32),
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let settings = &crate::settings::SettingsStore::global(cx).read(cx).settings;
        let show_hidden = settings.show_hidden;
        let network_thumbnails = settings.network_thumbnails;
        let mode = self.mode;
        let delay = self.mode.delay();
        #[cfg(feature = "plugins")]
        let plugin = self.mode.plugin();
        let services = self.services.clone();
        let svg = cx.svg_renderer();

        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor();
            let reader_services = services.clone();
            let work = async {
                if !delay.is_zero() {
                    executor.timer(delay).await;
                }
                let permit = READS.acquire().await;
                let (ready, result) = flume::bounded(1);
                crate::explorer::spawn_thread("popup-preview", move || {
                    let _permit = permit;
                    if ready.is_disconnected() {
                        return;
                    }
                    let preview = ReadPreview::read(
                        &reader_services,
                        path,
                        mode,
                        show_hidden,
                        network_thumbnails,
                        target,
                        &svg,
                    );
                    let _ = ready.send(preview);
                });
                result.recv_async().await.ok().flatten()
            };
            #[cfg(feature = "plugins")]
            let read = if plugin {
                use crate::plugins::limits::{PREVIEW_TIMEOUT, before_timeout};
                let Some(read) = before_timeout(work, executor.timer(PREVIEW_TIMEOUT)).await else {
                    let _ = this.update(cx, |this, cx| {
                        this.missing = true;
                        cx.emit(PreviewStatusEvent {
                            request_id,
                            status: "deadline_exceeded",
                        });
                        cx.notify();
                    });
                    return;
                };
                read
            } else {
                work.await
            };
            #[cfg(not(feature = "plugins"))]
            let read = work.await;
            let (events, updates) = flume::unbounded();
            let watch_text = this
                .update(cx, |this, cx| {
                    this.install_selection(request_id, read, services, events, cx)
                })
                .unwrap_or(false);
            if !watch_text {
                return;
            }
            while let Ok(event) = updates.recv_async().await {
                if let AppEvent::PreviewText { update, .. } = event
                    && this
                        .update(cx, |this, cx| {
                            if let Some(Preview {
                                body: PreviewBody::Text { doc, .. },
                                ..
                            }) = &this.preview
                            {
                                doc.apply(update);
                                cx.notify();
                            }
                        })
                        .is_err()
                {
                    break;
                }
            }
        })
    }

    fn install_selection(
        &mut self,
        request_id: u64,
        read: Option<ReadPreview>,
        services: Services,
        events: flume::Sender<AppEvent>,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut watch_text = false;
        let status = if let Some(ReadPreview { path, entry, data }) = read {
            let mut preview = Preview {
                path,
                entry,
                body: PreviewBody::Cloud,
            };
            let status = if let Some(data) = data {
                let status = match &data {
                    PreviewData::Nothing => "unsupported",
                    PreviewData::Unreadable(_) => "unavailable",
                    _ => "ready",
                };
                watch_text = matches!(&data, PreviewData::Text(_));
                let reader = watch_text.then(|| Reader {
                    fs: services.fs,
                    shell: services.shell,
                    tx: events,
                });
                preview.apply_data(request_id, data, reader, None);
                status
            } else {
                "cloud_placeholder"
            };
            self.preview = Some(preview);
            status
        } else {
            self.missing = true;
            "unavailable"
        };
        cx.emit(PreviewStatusEvent { request_id, status });
        cx.notify();
        watch_text
    }

    fn release_selection(&mut self, cx: &mut App) {
        self.load = None;
        self.missing = false;
        release_preview(self.preview.take(), cx);
    }
}

impl Render for EmbeddedPreview {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let ratio = f32::from(viewport.width).max(1.) / f32::from(viewport.height).max(1.);
        div()
            .size_full()
            .overflow_hidden()
            .bg(theme::surface())
            .when_some(self.preview.as_ref(), |view, preview| {
                view.child(PreviewPane::preview_body(
                    preview,
                    &self.scroll,
                    self.bars.clone(),
                    ratio,
                ))
            })
            .when(self.missing, |view| {
                view.flex()
                    .items_center()
                    .justify_center()
                    .text_size(theme::fs_12())
                    .text_color(theme::text_subtle())
                    .child(t!("preview.no_preview").into_owned())
            })
    }
}
