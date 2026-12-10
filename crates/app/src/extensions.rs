//! Optional dependencies for features implemented by Iris. The catalog is fixed by this build.
//! Each release publishes a JSON manifest and a detached minisign signature with the trusted
//! comment `file:<manifest asset> version:1`. The signed manifest contains the binary's size
//! and SHA-256. Publish the versioned binary before updating the manifest and signature.
//! The existing `cargo xtask sign-file <manifest> <asset> 1 <asset>.minisig` signs the manifest.

pub(crate) mod download_notice;
mod store;
pub(crate) mod video_tools;

use std::{collections::HashMap, sync::Arc};

use gpui::{App, Global};
use rust_i18n::t;

use crate::platform::http::HttpError;
use crate::update::Version;

pub(crate) use store::{Error, Release};
use store::{Snapshot, Store};

// Publish the manifest, its .minisig, and the versioned payload as assets of this release.
const ASSETS: &str = "https://github.com/Nyapurasu/Iris/releases/download/iris-archive-tools-1.4.2";
const ARCH: &str = std::env::consts::ARCH;
const MANIFEST_FORMAT: &str = "1";
const MAX_MANIFEST: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Component {
    ArchiveTools,
}

impl Component {
    pub(crate) const ALL: &[Self] = &[Self::ArchiveTools];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::ArchiveTools => "archive-tools",
        }
    }

    fn abi(self) -> u32 {
        match self {
            Self::ArchiveTools => iris_core::archive::wire::ABI,
        }
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::ArchiveTools => "extensions.archive_title",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::ArchiveTools => "extensions.archive_desc",
        }
    }

    fn manifest_asset(self) -> String {
        format!("iris-component-{}-{ARCH}.json", self.id())
    }

    /// For the built-in feature's background loader. Retain the returned file while using its
    /// path so updates/uninstalls can switch future requests without removing the current DLL.
    #[cfg(not(test))]
    pub(crate) fn ready(self) -> Result<Option<(std::path::PathBuf, std::fs::File)>, Error> {
        Store::local(self)?.ready()
    }

    #[cfg(not(test))]
    pub(crate) fn maintenance_payload(
        self,
    ) -> Result<Option<(std::path::PathBuf, std::fs::File)>, Error> {
        Store::local(self)?.maintenance_payload()
    }
    pub(crate) fn cache_use(self) -> Result<Option<std::fs::File>, Error> {
        if cfg!(test) {
            return Ok(None);
        }
        Store::local(self)?.cache_use().map(Some)
    }

    pub(crate) fn published_reader(self) -> std::io::Result<Option<std::fs::File>> {
        if cfg!(test) {
            return Ok(None);
        }
        Store::local(self)
            .map_err(std::io::Error::other)?
            .published_reader()
            .map(Some)
    }

    /// Signed active payload path. Background callers verify and pin it before first loading.
    pub(crate) fn payload(self) -> Result<Option<std::path::PathBuf>, Error> {
        Store::local(self)?.active_payload()
    }
}

#[derive(Clone, Default)]
pub(crate) struct Status {
    pub(crate) local: Snapshot,
    pub(crate) available: Option<Release>,
    pub(crate) checked: bool,
    pub(crate) recovered: Option<std::path::PathBuf>,
    pub(crate) busy: Option<Action>,
    pub(crate) error: Option<Arc<Error>>,
}

#[derive(Clone)]
pub(crate) enum Action {
    Read,
    Check,
    InstallLatest,
    Install(Release),
    Remove,
}

#[derive(Default)]
struct State(HashMap<Component, Status>);
impl Global for State {}

fn set(component: Component, status: Status, cx: &mut App) {
    cx.default_global::<State>().0.insert(component, status);
    cx.refresh_windows();
}

pub(crate) fn status(component: Component, cx: &App) -> Status {
    cx.try_global::<State>()
        .and_then(|state| state.0.get(&component))
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn enter(cx: &mut App) {
    // Settings UI tests must stay out of the real component directory.
    if cfg!(test) {
        return;
    }
    for &component in Component::ALL {
        start(component, Action::Read, cx);
    }
}

pub(crate) fn start(component: Component, action: Action, cx: &mut App) {
    let mut state = status(component, cx);
    if state.busy.is_some() {
        return;
    }
    state.busy = Some(action.clone());
    state.error = None;
    set(component, state.clone(), cx);
    let install = matches!(action, Action::InstallLatest | Action::Install(_))
        .then(|| download_notice::begin(component.id(), component.title(), cx));
    let (tx, rx) = flume::bounded(1);
    crate::platform::spawn_thread("iris-component", move || {
        let latest = matches!(action, Action::InstallLatest);
        let result = run(component, action, &mut state, install.as_ref());
        if let Some(install) = install {
            install.finish(
                result.is_ok()
                    && (!latest
                        || state
                            .available
                            .as_ref()
                            .is_some_and(|release| release.compatible(component))),
            );
        }
        if let Err(error) = result {
            state.error = Some(Arc::new(error));
        }
        state.busy = None;
        let _ = tx.send(state);
    });
    cx.spawn(async move |cx| {
        let result = rx.recv_async().await;
        cx.update(|cx| {
            let updated = result.unwrap_or_else(|error| {
                let mut current = status(component, cx);
                current.busy = None;
                current.error = Some(Arc::new(Error::Io(std::io::Error::other(error))));
                current
            });
            set(component, updated, cx);
        });
    })
    .detach();
}

fn run(
    component: Component,
    action: Action,
    status: &mut Status,
    install: Option<&download_notice::Install>,
) -> Result<(), Error> {
    let store = Store::local(component)?;
    let changed = matches!(
        action,
        Action::InstallLatest | Action::Install(_) | Action::Remove
    );
    let result = match action {
        Action::Read => Ok(()),
        Action::Check | Action::InstallLatest => {
            fetch_release(component, &store).and_then(|release| {
                status.checked = true;
                status.available = release;
                if matches!(action, Action::InstallLatest)
                    && let Some(release) = status
                        .available
                        .as_ref()
                        .filter(|r| r.compatible(component))
                {
                    install_release(component, &store, release, install)?;
                }
                Ok(())
            })
        }
        Action::Install(release) => install_release(component, &store, &release, install),
        Action::Remove => remove_archive(&store, false).map(|path| status.recovered = path),
    };
    if changed && result.is_ok() && component == Component::ArchiveTools {
        crate::archive_tools::reset();
    }
    match store.snapshot() {
        Ok(local) => status.local = local,
        Err(error) if result.is_ok() => return Err(error),
        Err(_) => {}
    }
    result
}

/// Resume a component removal interrupted by a process exit. No polling is required.
pub(crate) fn maintain_archive_cache() {
    let Ok(store) = Store::local(Component::ArchiveTools) else {
        return;
    };
    if store.pending_removal() {
        if let Err(error) = remove_archive(&store, true) {
            log::warn!("Archive cache cleanup: {error}");
        }
    } else if store.has_receipt() {
        crate::archive_tools::reap_previous_logons();
    }
}

fn remove_archive(store: &Store<'_>, resume: bool) -> Result<Option<std::path::PathBuf>, Error> {
    let mut recovery = None;
    let deferred = store.remove_when(
        resume,
        |locked| {
            use crate::uninstall::busy::{Busy, decide};
            decide(false, true, || {
                let mut busy = Busy::read(false);
                if busy == Busy::default() && locked() {
                    busy.transfer = true;
                }
                busy
            })
        },
        || {
            recovery = crate::platform::windows::uninstall_cleanup::archive_cache(
                &crate::paths::scratch_dir(),
                false,
            )?;
            if let Some(path) = &recovery {
                log::info!("Recovered archive edits: {}", path.display());
            }
            crate::archive_tools::reset();
            Ok(())
        },
    )?;
    if deferred && !resume {
        crate::archive_tools::reset();
        crate::platform::spawn_thread("archive-retire", || {
            if let Ok(store) = Store::local(Component::ArchiveTools)
                && store.pending_removal()
                && let Err(error) = remove_archive(&store, true)
            {
                log::warn!("Deferred archive cleanup: {error}");
            }
        });
    }
    Ok(recovery)
}

fn install_release(
    component: Component,
    store: &Store<'_>,
    release: &Release,
    install: Option<&download_notice::Install>,
) -> Result<(), Error> {
    let url = format!("{ASSETS}/{}", release.asset(component));
    store.install(release, |file, size| {
        let mut progress = install.map(|install| install.download(size));
        crate::platform::http::get_resumed_via(
            &url,
            file,
            &mut |done, total| {
                if let Some(report) = &mut progress {
                    report(done);
                }
                done <= size && total.is_none_or(|total| total <= size)
            },
            None,
        )?;
        if let Some(install) = install {
            install.installing();
        }
        Ok(())
    })
}

fn fetch_release(component: Component, store: &Store<'_>) -> Result<Option<Release>, Error> {
    let asset = component.manifest_asset();
    let url = format!("{ASSETS}/{asset}");
    let agent = format!("Iris/{}", crate::build_info::VERSION);
    let get =
        |url: &str| crate::platform::windows::http::get_small_text(&agent, url, MAX_MANIFEST, None);
    let manifest = match get(&url) {
        Ok(manifest) => manifest,
        Err(HttpError::Status(404)) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let signature = get(&format!("{url}.minisig"))?;
    store.release(manifest, signature).map(Some)
}

impl Error {
    pub(crate) fn label(&self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Busy => t!("extensions.busy_elsewhere"),
            Self::Invalid => t!("extensions.invalid"),
            Self::Incompatible => t!("extensions.incompatible"),
            Self::NewerInstalled => t!("extensions.newer_installed"),
            Self::Io(_) | Self::Http(_) => {
                t!("extensions.error", error = self.to_string())
            }
        }
    }
}
