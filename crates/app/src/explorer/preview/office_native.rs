//! Windows hosts the registered previewer out of process. The GPUI element
//! owns only a sender. All blocking calls and child HWNDs stay on one STA.
mod pages;
mod word;
use super::{PageTurn, Preview, PreviewBody};
use gpui::{AnyElement, canvas, prelude::*};
pub(super) use pages::Pages;
use std::collections::HashMap;
use std::sync::{
    OnceLock, Weak,
    atomic::{AtomicBool, Ordering},
};
use std::{cell::RefCell, rc::Rc, sync::Arc};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    time::{Duration, Instant, SystemTime},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
    Graphics::Gdi::ClientToScreen,
    System::Com::{
        CLSCTX_LOCAL_SERVER, CLSIDFromString, COINIT_APARTMENTTHREADED, CoCreateInstance,
        CoFreeUnusedLibraries, CoInitializeEx, CoUninitialize, STGM_READ, STGM_SHARE_DENY_NONE,
    },
    UI::{
        Shell::{
            ASSOCF_NONE, ASSOCSTR_SHELLEXTENSION, AssocQueryStringW, IPreviewHandler,
            PropertiesSystem::{IInitializeWithFile, IInitializeWithStream},
            SHCreateStreamOnFileEx,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, EnumChildWindows, EnumWindows,
            GA_ROOT, GW_OWNER, GWL_EXSTYLE, GetAncestor, GetClassNameW, GetForegroundWindow,
            GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
            IsIconic, IsWindow, IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, PostMessageW,
            SW_HIDE, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
            TranslateMessage, WM_CLOSE, WM_QUIT, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
        },
    },
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, PWSTR, Result, w};

#[derive(Clone, PartialEq)]
struct Request {
    paginate: bool,
    parent: isize,
    path: PathBuf,
    modified: Option<SystemTime>,
    rect: [i32; 4],
}

impl Request {
    fn same_file(&self, other: &Self) -> bool {
        self.parent == other.parent && self.path == other.path && self.modified == other.modified
    }
    fn bounds(&self) -> RECT {
        RECT {
            right: self.rect[2],
            bottom: self.rect[3],
            ..Default::default()
        }
    }
}

// The worker keeps the strong reference until CoUninitialize returns.
thread_local! {
    static WORKERS: RefCell<Vec<(isize,Weak<AtomicBool>)>> = const { RefCell::new(Vec::new()) };
}

fn stop_workers(parent: Option<isize>) -> Vec<Weak<AtomicBool>> {
    WORKERS.with_borrow_mut(|workers| {
        workers.retain(|(_, w)| w.strong_count() != 0);
        workers
            .iter()
            .filter(|(id, _)| parent.is_none_or(|p| p == *id))
            .map(|(_, w)| {
                if let Some(stop) = w.upgrade() {
                    stop.store(true, Ordering::Release);
                }
                Weak::clone(w)
            })
            .collect()
    })
}

/// Unload the document while the native host still has its owner. Defer
/// closing only this window, leaving the UI responsive to COM messages.
pub(crate) fn before_window_close(window: &mut gpui::Window, cx: &mut gpui::App) -> bool {
    let Some(parent) = crate::shell::window_ref(window) else {
        return true;
    };
    let workers = stop_workers(Some(parent.raw()));
    if workers.is_empty() {
        return true;
    }
    window
        .spawn(cx, async move |cx| {
            let deadline = Instant::now() + Duration::from_millis(4000);
            while workers.iter().any(|w| w.strong_count() != 0) && Instant::now() < deadline {
                cx.background_executor()
                    .timer(Duration::from_millis(10))
                    .await;
            }
            let _ = cx.update(|window, _| window.remove_window());
        })
        .detach();
    false
}

/// Routes programmatic closes through `before_window_close` because `remove_window` bypasses `WM_CLOSE`.
pub(crate) fn close_window(window: &mut gpui::Window, cx: &mut gpui::App) {
    if before_window_close(window, cx) {
        window.remove_window();
    }
}

/// Explicit quit and programmatic window removal can bypass WM_CLOSE.
pub(crate) fn finish_office_previews() {
    let workers = stop_workers(None);
    let deadline = Instant::now() + Duration::from_millis(4500);
    while workers.iter().any(|w| w.strong_count() != 0) {
        if Instant::now() >= deadline {
            log::warn!("Office preview shutdown timed out");
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    word::wait_for_retirements(deadline);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Status {
    Loading,
    Ready,
    Unavailable,
}

enum WorkerUpdate {
    Status(PathBuf, Status),
    Pages(PathBuf, Option<Pages>),
}

struct Session {
    last: Option<Request>,
    tx: Option<Sender<Command>>,
    pages: Option<Pages>,
    status: Option<Status>,
    pane: Option<gpui::WeakEntity<super::pane::PreviewPane>>,
    _quit: gpui::Subscription,
}

enum Command {
    Show(Request),
    Turn(PathBuf, PageTurn),
}

#[derive(Default, Clone)]
pub(super) struct Navigation {
    session: Rc<RefCell<Option<gpui::WeakEntity<Session>>>>,
    #[cfg(test)]
    test_session: Rc<RefCell<Option<gpui::Entity<Session>>>>,
}

impl Navigation {
    pub(super) fn pages(&self, path: &Path, cx: &gpui::App) -> Option<Pages> {
        let entity = self.session.borrow().as_ref()?.upgrade()?;
        let s = entity.read(cx);
        (s.last.as_ref()?.path == path).then_some(s.pages).flatten()
    }

    pub(super) fn is_loading(&self, path: &Path, cx: &gpui::App) -> bool {
        let Some(entity) = self
            .session
            .borrow()
            .as_ref()
            .and_then(gpui::WeakEntity::upgrade)
        else {
            return false;
        };
        let s = entity.read(cx);
        s.last.as_ref().is_some_and(|r| r.path == path) && s.status == Some(Status::Loading)
    }

    #[cfg(test)]
    pub(super) fn set_loading_for_test(
        &self,
        path: PathBuf,
        loading: bool,
        pane: gpui::WeakEntity<super::pane::PreviewPane>,
        cx: &mut gpui::App,
    ) {
        let status = if loading {
            Status::Loading
        } else {
            Status::Ready
        };
        if let Some(entity) = self
            .session
            .borrow()
            .as_ref()
            .and_then(gpui::WeakEntity::upgrade)
        {
            entity.update(cx, |s, cx| {
                s.last = Some(Request {
                    paginate: true,
                    parent: 0,
                    path,
                    modified: None,
                    rect: [0, 0, 100, 100],
                });
                s.status = Some(status);
                s.pane = Some(pane);
                cx.notify();
            });
            return;
        }
        let entity = cx.new(|_| Session {
            last: Some(Request {
                paginate: true,
                parent: 0,
                path,
                modified: None,
                rect: [0, 0, 100, 100],
            }),
            tx: None,
            pages: None,
            status: Some(status),
            pane: Some(pane),
            _quit: gpui::Subscription::new(|| {}),
        });
        *self.session.borrow_mut() = Some(entity.downgrade());
        *self.test_session.borrow_mut() = Some(entity);
    }

    pub(super) fn turn(&self, path: &Path, turn: PageTurn, cx: &gpui::App) -> bool {
        let Some(entity) = self
            .session
            .borrow()
            .as_ref()
            .and_then(gpui::WeakEntity::upgrade)
        else {
            return false;
        };
        let s = entity.read(cx);
        s.pages.is_some()
            && s.last.as_ref().is_some_and(|r| r.path == path)
            && s.tx
                .as_ref()
                .is_some_and(|tx| tx.send(Command::Turn(path.to_owned(), turn)).is_ok())
    }
}

impl Session {
    fn start(parent: isize, cx: &mut gpui::Context<Self>) -> Self {
        let (tx, rx) = mpsc::channel();
        let (updates, events) = flume::unbounded::<WorkerUpdate>();
        let (done, finished) = flume::bounded::<()>(1);
        let stop = Arc::new(AtomicBool::new(false));
        WORKERS.with_borrow_mut(|workers| {
            workers.retain(|(_, w)| w.strong_count() != 0);
            workers.push((parent, Arc::downgrade(&stop)));
        });
        let _ = std::thread::Builder::new()
            .name("office-preview".into())
            .spawn(move || {
                run(&rx, &updates, &stop);
                let _ = done.send(());
            });
        let quit = cx.on_app_quit(move |this, _| {
            this.tx.take();
            let finished = finished.clone();
            async move {
                let _ = finished.recv_async().await;
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(update) = events.recv_async().await {
                if this
                    .update(cx, |s, cx| {
                        let mut changed = false;
                        match update {
                            WorkerUpdate::Status(path, status) => {
                                if s.last.as_ref().is_some_and(|r| r.path == path)
                                    && s.status != Some(status)
                                {
                                    s.status = Some(status);
                                    changed = true;
                                }
                            }
                            WorkerUpdate::Pages(path, pages) => {
                                if s.last.as_ref().is_some_and(|r| r.path == path)
                                    && s.pages != pages
                                {
                                    s.pages = pages;
                                    changed = true;
                                }
                            }
                        }
                        if changed {
                            cx.notify();
                            if let Some(pane) = s.pane.clone() {
                                let _ = pane.update(cx, |_, cx| cx.notify());
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            last: None,
            tx: Some(tx),
            pages: None,
            status: None,
            pane: None,
            _quit: quit,
        }
    }
}

fn supported(path: &Path) -> bool {
    path.is_absolute()
        && !iris_core::remote::is_remote(path)
        && path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "doc"
                    | "docx"
                    | "docm"
                    | "xls"
                    | "xlsx"
                    | "xlsm"
                    | "xlsb"
                    | "ppt"
                    | "pptx"
                    | "pptm"
                    | "pps"
                    | "ppsx"
                    | "wps"
                    | "et"
                    | "dps"
            )
        })
}

const OFFICE_PROBE_EXTS: &[&str] = &[".docx", ".xlsx", ".pptx", ".doc", ".xls", ".ppt"];

fn class_for_ext(ext_with_dot: &str) -> Result<GUID> {
    let ext = HSTRING::from(ext_with_dot);
    let mut buf = [0u16; 80];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` has `len` UTF-16 elements and `ext` is null-terminated.
    unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_SHELLEXTENSION,
            &ext,
            w!("{8895B1C6-B41F-4C1C-A562-0D564250836F}"),
            Some(PWSTR(buf.as_mut_ptr())),
            &raw mut len,
        )
        .ok()?;
    }
    buf[79] = 0;
    // SAFETY: `buf` is guaranteed null-terminated within bounds.
    unsafe { CLSIDFromString(PCWSTR(buf.as_ptr())) }
}

fn has_handler_for_ext(ext_with_dot: &str) -> bool {
    static CACHE: OnceLock<parking_lot::Mutex<HashMap<String, bool>>> = OnceLock::new();
    let normalized = ext_with_dot.to_ascii_lowercase();
    let cache = CACHE.get_or_init(|| parking_lot::Mutex::new(HashMap::new()));
    if let Some(&found) = cache.lock().get(&normalized) {
        return found;
    }
    let found = class_for_ext(&normalized).is_ok();
    cache.lock().insert(normalized, found);
    found
}

fn has_handler_for_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    has_handler_for_ext(&format!(".{ext}"))
}

/// Whether Windows has a registered native Office/WPS preview handler for common Office formats.
pub(crate) fn office_preview_installed() -> bool {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    *INSTALLED.get_or_init(|| OFFICE_PROBE_EXTS.iter().any(|ext| has_handler_for_ext(ext)))
}

pub(super) fn overlay(
    preview: &Preview,
    visible: bool,
    navigation: &Navigation,
    paginate: bool,
    pane: gpui::WeakEntity<super::pane::PreviewPane>,
    cx: &gpui::App,
) -> Option<AnyElement> {
    if !visible
        || preview.entry.is_dir_like()
        || preview.entry.is_cloud_placeholder()
        || matches!(preview.body, PreviewBody::Cloud)
        || !supported(&preview.path)
        || !has_handler_for_path(&preview.path)
    {
        return None;
    }
    let path = preview.path.clone();
    let footer = paginate && navigation.pages(&path, cx).is_some();
    let navigation = navigation.clone();
    let modified = preview.entry.modified;
    Some(
        canvas(
            move |bounds, window, cx| {
                let Some(parent) = crate::shell::window_ref(window) else {
                    return;
                };
                let bounds = bounds.intersect(&window.content_mask().bounds);
                if bounds.size.width <= gpui::px(1.) || bounds.size.height <= gpui::px(1.) {
                    return;
                }
                let scale = window.scale_factor();
                let rect = [
                    bounds.origin.x,
                    bounds.origin.y,
                    bounds.size.width,
                    bounds.size.height,
                ]
                .map(|v| (f32::from(v) * scale).round() as i32);
                let request = Request {
                    paginate,
                    parent: parent.raw(),
                    path,
                    modified,
                    rect,
                };
                let state = window.use_keyed_state("office-native-host", cx, |_, cx| {
                    Session::start(request.parent, cx)
                });
                *navigation.session.borrow_mut() = Some(state.downgrade());
                let started_new = state.update(cx, |s, cx| {
                    s.pane = Some(pane.clone());
                    if s.last.as_ref() != Some(&request) {
                        let new_file = !s.last.as_ref().is_some_and(|r| r.same_file(&request));
                        if new_file {
                            s.pages = None;
                            s.status = Some(Status::Loading);
                        }
                        let sent =
                            s.tx.as_ref()
                                .is_some_and(|tx| tx.send(Command::Show(request.clone())).is_ok());
                        if !sent {
                            let pane_ref = s.pane.clone();
                            *s = Session::start(request.parent, cx);
                            s.pane = pane_ref;
                            let restarted = s
                                .tx
                                .as_ref()
                                .is_some_and(|tx| tx.send(Command::Show(request.clone())).is_ok());
                            s.status = Some(if restarted {
                                Status::Loading
                            } else {
                                Status::Unavailable
                            });
                        }
                        s.last = Some(request);
                        return new_file || !sent;
                    }
                    false
                });
                if started_new {
                    window.refresh();
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .bottom(if footer {
            crate::theme::h_ctl() + crate::theme::s_24()
        } else {
            gpui::px(0.)
        })
        .into_any_element(),
    )
}

fn class(path: &Path) -> Result<GUID> {
    class_for_ext(&format!(
        ".{}",
        path.extension().unwrap_or_default().to_string_lossy()
    ))
}

const WORD_PREVIEWER: GUID = GUID::from_u128(0x84f66100_ff7c_4fb4_b0c0_02cd7fb668fe);
const WARM_TTL: Duration = Duration::from_secs(5);

fn may_use_word(path: &Path, id: GUID) -> bool {
    id == WORD_PREVIEWER
        || path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "doc" | "docx" | "docm" | "dot" | "dotx" | "dotm" | "rtf"
                )
            })
}

type Warm = Vec<(GUID, IPreviewHandler, Option<Arc<word::Owner>>, Instant)>;

// Office controls live in another process, under a popup on our preview STA.
// Track the exact (Iris owner, popup) pairs, not every window belonging to Office.
static HOSTS: parking_lot::Mutex<Vec<(isize, isize)>> = parking_lot::Mutex::new(Vec::new());

pub(super) fn has_host(owner: isize) -> bool {
    HOSTS.lock().iter().any(|&(parent, _)| parent == owner)
}

pub(super) fn owns_foreground(owner: isize) -> bool {
    // SAFETY: read-only query. The returned handle is never dereferenced.
    let foreground = unsafe { GetForegroundWindow() };
    owns_window(owner, foreground)
}

fn owns_window(owner: isize, foreground: HWND) -> bool {
    // SAFETY: a stale or null handle just yields a null root.
    let mut root = unsafe { GetAncestor(foreground, GA_ROOT) };
    // Include popups opened by the previewer, but not sibling windows of the same app.
    for _ in 0..16 {
        if root.0.is_null() || root.0 as isize == owner {
            break;
        }
        if HOSTS.lock().contains(&(owner, root.0 as isize)) {
            return true;
        }
        // SAFETY: GW_OWNER is a read-only HWND query, including across processes.
        let Ok(parent) = (unsafe { GetWindow(root, GW_OWNER) }) else {
            break;
        };
        root = parent;
    }
    false
}

struct Host(HWND, IPreviewHandler, GUID, Option<Arc<word::Owner>>);
impl Drop for Host {
    fn drop(&mut self) {
        HOSTS.lock().retain(|&(_, host)| host != self.0.0 as isize);
        // SAFETY: STA thread hides the owned host child window before COM unload.
        let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
        // SAFETY: COM preview handler is called from its creating STA apartment.
        if let Err(error) = unsafe { self.1.Unload() } {
            log::warn!("Office preview unload failed: {error}");
        }
        // SAFETY: destroys the owned host child window created in `attach`.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

impl Host {
    fn retire(self, warm: &mut Warm) {
        // Keep the COM server warm, but release the document and HWND now.
        warm.push((self.2, self.1.clone(), self.3.clone(), Instant::now()));
        drop(self);
    }
    fn open(req: &Request, warm: &mut Warm) -> Result<Self> {
        let id = class(&req.path)?;
        let track_word = may_use_word(&req.path, id);
        if let Some(i) = warm.iter().position(|(key, ..)| *key == id) {
            let (_, handler, owner, _) = warm.swap_remove(i);
            let opening = track_word.then(word::OpeningGuard::enter);
            let before = (track_word && owner.is_none()).then(word::Snapshot::capture);
            if let Ok(mut host) = Self::attach(req, id, handler, None) {
                host.3 = owner;
                if let Some(before) = before.as_ref() {
                    host.3 = word::Owner::capture(host.0, before);
                }
                drop(opening);
                return Ok(host);
            }
            let _ = drain_sta_messages();
            // SAFETY: STA COM initialized; flush unused proxy before retiring warm/orphan owners.
            unsafe { CoFreeUnusedLibraries() };
            drop(owner);
            if let Some(before) = before.as_ref() {
                drop(word::Owner::capture_new_orphan(before));
            }
            drop(opening);
        }
        let attempts = if track_word { 2 } else { 1 };
        for attempt in 0..attempts {
            let opening = track_word.then(word::OpeningGuard::enter);
            let before = track_word.then(word::Snapshot::capture);
            // SAFETY: this STA requests only a registered out-of-process class.
            let handler: IPreviewHandler = match unsafe {
                CoCreateInstance(&raw const id, None, CLSCTX_LOCAL_SERVER)
            } {
                Ok(handler) => handler,
                Err(err) => {
                    if let Some(before) = before.as_ref() {
                        let _ = drain_sta_messages();
                        // SAFETY: STA COM initialized; flush unused proxy before retiring orphan.
                        unsafe { CoFreeUnusedLibraries() };
                        drop(word::Owner::capture_new_orphan(before));
                    }
                    drop(opening);
                    if track_word && attempt == 0 && word::has_pending_retirements() {
                        word::wait_for_retirements(Instant::now() + Duration::from_millis(3000));
                        continue;
                    }
                    return Err(err);
                }
            };
            match Self::attach(req, id, handler, None) {
                Ok(mut host) => {
                    if let Some(before) = before.as_ref() {
                        host.3 = word::Owner::capture(host.0, before);
                    }
                    drop(opening);
                    return Ok(host);
                }
                Err(err) => {
                    if let Some(before) = before.as_ref() {
                        let _ = drain_sta_messages();
                        // SAFETY: STA COM initialized; flush unused proxy before retiring orphan.
                        unsafe { CoFreeUnusedLibraries() };
                        drop(word::Owner::capture_new_orphan(before));
                    }
                    drop(opening);
                    if track_word && attempt == 0 && word::has_pending_retirements() {
                        word::wait_for_retirements(Instant::now() + Duration::from_millis(3000));
                        continue;
                    }
                    return Err(err);
                }
            }
        }
        unreachable!()
    }
    fn attach(
        req: &Request,
        id: GUID,
        handler: IPreviewHandler,
        owner: Option<Arc<word::Owner>>,
    ) -> Result<Self> {
        let file = HSTRING::from(req.path.as_os_str());
        let [x, y, width, height] = req.rect;
        let parent = HWND(req.parent as _);
        // SAFETY: STA thread creates the child container window under `parent`.
        let child = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                None,
                WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                x,
                y,
                width,
                height,
                Some(parent),
                None,
                None,
                None,
            )?
        };
        let host = Self(child, handler, id, owner);
        HOSTS.lock().push((req.parent, child.0 as isize));
        if let Ok(init) = host.1.cast::<IInitializeWithStream>() {
            // SAFETY: opens read-only shared stream on valid `HSTRING` path.
            let stream = unsafe {
                SHCreateStreamOnFileEx(&file, (STGM_READ | STGM_SHARE_DENY_NONE).0, 0, false, None)?
            };
            // SAFETY: COM interface created on this STA.
            unsafe { init.Initialize(&stream, STGM_READ.0)? };
        } else {
            let init = host.1.cast::<IInitializeWithFile>()?;
            // SAFETY: COM interface created on this STA with valid `HSTRING` path.
            unsafe { init.Initialize(&file, STGM_READ.0)? };
        }
        // SAFETY: binds child host window to preview handler on its STA.
        unsafe { host.1.SetWindow(child, &req.bounds())? };
        // SAFETY: starts preview rendering on this STA after initialization.
        unsafe { host.1.DoPreview()? };
        Ok(host)
    }
    fn position(&self, req: &Request, resize: bool) -> Result<()> {
        let [x, y, width, height] = req.rect;
        // GPUI uses a non-redirected DirectComposition surface. Office needs a
        // redirected surface of its own for GDI. This owned, non-activating
        // window tracks the exact client rectangle without a taskbar entry.
        let owner = HWND(req.parent as _);
        // SAFETY: checks parent HWND validity before querying geometry.
        if !unsafe { IsWindow(Some(owner)) }.as_bool() {
            return Err(windows::core::Error::from_thread());
        }
        // SAFETY: queries owner window visibility.
        let owner_visible = unsafe { IsWindowVisible(owner) }.as_bool();
        // SAFETY: queries owner minimized state.
        let owner_iconic = unsafe { IsIconic(owner) }.as_bool();
        if !owner_visible || owner_iconic {
            // SAFETY: queries owned child window visibility before hiding.
            if unsafe { IsWindowVisible(self.0) }.as_bool() {
                // SAFETY: hides child preview container while parent is hidden/minimized.
                let _ = unsafe { ShowWindow(self.0, SW_HIDE) };
            }
            return Ok(());
        }
        let mut point = POINT { x, y };
        // SAFETY: converts client coordinates for verified live owner HWND.
        unsafe { ClientToScreen(owner, &raw mut point) }.ok()?;
        let mut current = RECT::default();
        // SAFETY: queries screen rect of this STA's owned child window.
        unsafe { GetWindowRect(self.0, &raw mut current)? };
        // SAFETY: queries child visibility to skip redundant SetWindowPos.
        let self_visible = unsafe { IsWindowVisible(self.0) }.as_bool();
        if !resize && current.left == point.x && current.top == point.y && self_visible {
            return Ok(());
        }
        // SAFETY: repositions owned non-activating child container on its STA.
        unsafe {
            SetWindowPos(
                self.0,
                None,
                point.x,
                point.y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOZORDER,
            )?;
        };
        if resize {
            // SAFETY: updates COM handler bounds after resizing the host window.
            unsafe { self.1.SetRect(&req.bounds())? };
        }
        Ok(())
    }
}

fn run(rx: &Receiver<Command>, updates: &flume::Sender<WorkerUpdate>, stop: &AtomicBool) {
    // SAFETY: paired exactly once on this worker after all COM pointers are released.
    if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_err() {
        return;
    }
    let owners = pump(rx, updates, stop);
    // SAFETY: balances CoInitializeEx above, releasing every proxy before retiring Word.
    unsafe { CoUninitialize() };
    drop(owners);
    if stop.load(Ordering::Acquire) {
        word::wait_for_retirements(Instant::now() + Duration::from_millis(3600));
    }
}

fn drain_sta_messages() -> bool {
    let mut msg = MSG::default();
    // SAFETY: only pull messages from this worker's own STA queue.
    while unsafe { PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
        if msg.message == WM_QUIT {
            return true;
        }
        // SAFETY: `msg` was just dequeued by `PeekMessageW` above.
        let _ = unsafe { TranslateMessage(&raw const msg) };
        // SAFETY: `msg` was just dequeued by `PeekMessageW` above.
        let _ = unsafe { DispatchMessageW(&raw const msg) };
    }
    false
}

fn retire_expired_warm(warm: &mut Warm) {
    let mut expired = Vec::new();
    let mut i = 0;
    while i < warm.len() {
        if warm[i].3.elapsed() >= WARM_TTL {
            let (_, handler, owner, _) = warm.swap_remove(i);
            drop(handler);
            if let Some(owner) = owner {
                expired.push(owner);
            }
        } else {
            i += 1;
        }
    }
    if !expired.is_empty() {
        let _ = drain_sta_messages();
        // SAFETY: STA COM initialized; let out-of-proc proxy tear down before closing Word.
        unsafe { CoFreeUnusedLibraries() };
        drop(expired);
    }
}

fn finish_pump(mut host: Option<Host>, mut warm: Warm) -> Vec<Arc<word::Owner>> {
    let mut owners = Vec::new();
    if let Some(active) = host.as_mut()
        && let Some(owner) = active.3.take()
    {
        owners.push(owner);
    }
    for entry in &mut warm {
        if let Some(owner) = entry.2.take() {
            owners.push(owner);
        }
    }
    drop(host);
    drop(warm);
    let _ = drain_sta_messages();
    owners
}

fn pump(
    rx: &Receiver<Command>,
    updates: &flume::Sender<WorkerUpdate>,
    stop: &AtomicBool,
) -> Vec<Arc<word::Owner>> {
    let mut warm = Warm::new();
    let mut current: Option<Request> = None;
    let mut host: Option<Host> = None;
    let mut due = None;
    let mut place = false;
    let mut reported_ready = false;
    let mut last_pages = None;
    let mut check = Instant::now();
    let mut retry = None;
    loop {
        if stop.load(Ordering::Acquire) {
            return finish_pump(host, warm);
        }
        retire_expired_warm(&mut warm);
        if drain_sta_messages() {
            return finish_pump(host, warm);
        }
        loop {
            match rx.try_recv() {
                Ok(Command::Turn(path, turn)) => {
                    if current.as_ref().is_some_and(|r| r.path == path)
                        && let Some(active) = &host
                    {
                        // Retry once if Word's initial layout stopped short of the target screen.
                        retry = active.pages(Some(turn)).filter(|p| p.screens).map(|p| {
                            (Instant::now() + Duration::from_millis(125), p.current, turn)
                        });
                        check = Instant::now() + Duration::from_millis(45);
                    }
                }
                Ok(Command::Show(next)) => {
                    if !current.as_ref().is_some_and(|r| r.same_file(&next)) {
                        if let Some(old) = host.take() {
                            old.retire(&mut warm);
                        }
                        due = Some(Instant::now() + Duration::from_millis(75));
                        reported_ready = false;
                        last_pages = None;
                        retry = None;
                        check = Instant::now();
                        let _ =
                            updates.send(WorkerUpdate::Status(next.path.clone(), Status::Loading));
                    }
                    current = Some(next);
                    place = true;
                }
                Err(TryRecvError::Disconnected) => return finish_pump(host, warm),
                Err(TryRecvError::Empty) => break,
            }
        }
        if let Some(req) = &current {
            if due.is_some_and(|t| Instant::now() >= t) {
                due = None;
                match Host::open(req, &mut warm) {
                    Ok(open) => host = Some(open),
                    Err(err) => {
                        log::info!("Office preview unavailable: {err}");
                        let _ = updates
                            .send(WorkerUpdate::Status(req.path.clone(), Status::Unavailable));
                    }
                }
                // Process navigation or close requests before revealing the window.
                continue;
            }
            if let Some(active) = &host {
                if active.position(req, place).is_err() {
                    let _ =
                        updates.send(WorkerUpdate::Status(req.path.clone(), Status::Unavailable));
                    return finish_pump(host, warm);
                }
                if !reported_ready {
                    reported_ready = true;
                    let _ = updates.send(WorkerUpdate::Status(req.path.clone(), Status::Ready));
                }
                if let Some((at, from, turn)) = retry
                    && Instant::now() >= at
                {
                    retry = None;
                    if active.pages(None).is_some_and(|p| p.current == from) {
                        active.pages(Some(turn));
                    }
                    check = Instant::now() + Duration::from_millis(45);
                }
                if req.paginate && Instant::now() >= check {
                    let pages = active.pages(None);
                    if last_pages != pages {
                        let _ = updates.send(WorkerUpdate::Pages(req.path.clone(), pages));
                        last_pages = pages;
                    }
                    check = Instant::now() + Duration::from_millis(180);
                }
                place = false;
            }
        }
        std::thread::sleep(Duration::from_millis(16));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn office_focus_is_scoped_to_the_host_and_its_iris_window() {
        use windows::Win32::UI::WindowsAndMessaging::{WINDOW_STYLE, WS_CHILD};
        fn hidden(style: WINDOW_STYLE, parent: Option<HWND>) -> HWND {
            // SAFETY: the test thread creates and destroys the hidden window hierarchy.
            unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    w!("STATIC"),
                    None,
                    style,
                    0,
                    0,
                    100,
                    100,
                    parent,
                    None,
                    None,
                    None,
                )
                .unwrap()
            }
        }
        let iris = hidden(WS_POPUP, None);
        let host = hidden(WS_POPUP, Some(iris));
        let document = hidden(WS_CHILD, Some(host));
        let scrollbar = hidden(WS_CHILD, Some(document));
        let popup = hidden(WS_POPUP, Some(host));
        let sibling = hidden(WS_POPUP, Some(iris));
        let owner = iris.0 as isize;
        HOSTS.lock().push((owner, host.0 as isize));
        assert!(has_host(owner));
        for target in [host, document, scrollbar, popup] {
            assert!(owns_window(owner, target));
            assert!(!owns_window(sibling.0 as isize, target));
        }
        assert!(!owns_window(owner, sibling));
        assert!(!owns_window(owner, HWND::default()));
        HOSTS.lock().retain(|&(_, hwnd)| hwnd != host.0 as isize);
        assert!(!owns_window(owner, document));
        // SAFETY: destroying the test owner also destroys its popups and children.
        unsafe { DestroyWindow(iris).unwrap() };
    }

    #[test]
    fn closing_one_window_only_retires_its_own_workers() {
        let first = Arc::new(AtomicBool::new(false));
        let second = Arc::new(AtomicBool::new(false));
        WORKERS.with_borrow_mut(|workers| {
            workers.extend([(1, Arc::downgrade(&first)), (2, Arc::downgrade(&second))]);
        });
        let retiring = stop_workers(Some(1));
        assert_eq!(retiring.len(), 1);
        assert!(first.load(Ordering::Acquire));
        assert!(!second.load(Ordering::Acquire));
        drop(first);
        assert!(stop_workers(Some(1)).is_empty());
        assert_eq!(stop_workers(None).len(), 1);
        assert!(second.load(Ordering::Acquire));
        drop(second);
        assert!(stop_workers(None).is_empty());
    }

    #[test]
    fn scope() {
        assert!(supported(Path::new(r"C:\files\report.DoCx")));
        assert!(supported(Path::new(r"C:\files\slides.ppt")));
        assert!(!supported(Path::new("relative.xlsx")));
        assert!(!supported(Path::new(r"C:\files\report.pdf")));
    }

    #[test]
    #[ignore = "requires local Office previewers and IRIS_OFFICE_SAMPLES with sample.docx, sample.xlsx and sample.pptx"]
    fn local_handlers() {
        let root = PathBuf::from(std::env::var_os("IRIS_OFFICE_SAMPLES").unwrap());
        // SAFETY: test thread initializes STA COM apartment.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap() };
        // SAFETY: test thread creates hidden parent window for preview handlers.
        let parent = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                800,
                600,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let mut passed = 0;
        let mut warm = Warm::new();
        for ext in ["docx", "xlsx", "pptx", "docx", "xlsx", "pptx"] {
            let req = Request {
                paginate: false,
                parent: parent.0 as isize,
                path: root.join(format!("sample.{ext}")),
                modified: None,
                rect: [0, 0, 720, 540],
            };
            let start = Instant::now();
            log::info!("{ext} class {:?}", class(&req.path));
            match Host::open(&req, &mut warm).and_then(|h| h.position(&req, true).map(|()| h)) {
                Ok(host) => {
                    log::info!("{ext} preview {:?}", start.elapsed());
                    host.retire(&mut warm);
                    passed += 1;
                }
                Err(e) => log::warn!("{ext} failed {e:?}"),
            }
        }
        drop(warm);
        // SAFETY: test thread destroys hidden parent created above.
        unsafe { DestroyWindow(parent).unwrap() };
        // SAFETY: balances CoInitializeEx at test start.
        unsafe { CoUninitialize() };
        assert_eq!(passed, 6);
    }

    #[cfg(feature = "plugins")]
    fn write_minimal_docx(path: &Path) {
        use std::io::Write as _;
        let file = std::fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("[Content_Types].xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
  <Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>
  <Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>
  <Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>
</Types>"#,
        )
        .unwrap();
        zip.start_file("_rels/.rels", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/>
</Relationships>"#,
        )
        .unwrap();
        zip.start_file("docProps/core.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <dc:title>Test</dc:title>
  <dc:creator>Iris</dc:creator>
</cp:coreProperties>"#,
        )
        .unwrap();
        zip.start_file("docProps/app.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">
  <Application>Microsoft Office Word</Application>
</Properties>"#,
        )
        .unwrap();
        zip.start_file("word/_rels/document.xml.rels", opts)
            .unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>
</Relationships>"#,
        )
        .unwrap();
        zip.start_file("word/styles.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
</w:styles>"#,
        )
        .unwrap();
        zip.start_file("word/settings.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#,
        )
        .unwrap();
        zip.start_file("word/document.xml", opts).unwrap();
        let mut doc = String::from(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>"#,
        );
        for i in 0..80 {
            use std::fmt::Write as _;
            let _ = write!(
                doc,
                "<w:p><w:r><w:t>Iris Word preview residue test line {i}</w:t></w:r></w:p>"
            );
        }
        doc.push_str(
            r#"<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#,
        );
        zip.write_all(doc.as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    #[cfg(feature = "plugins")]
    fn running_word_pids() -> Vec<u32> {
        use windows::Win32::System::ProcessStatus::EnumProcesses;
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        };
        let mut pids = vec![0u32; 4096];
        let mut used = 0u32;
        let bytes = u32::try_from(pids.len() * std::mem::size_of::<u32>()).unwrap_or(u32::MAX);
        // SAFETY: `pids` buffer and `used` out-param are valid for `bytes`.
        if unsafe { EnumProcesses(pids.as_mut_ptr(), bytes, &raw mut used) }.is_err() {
            return Vec::new();
        }
        pids.truncate(used as usize / std::mem::size_of::<u32>());
        pids.into_iter()
            .filter(|&id| id != 0)
            .filter(|&id| {
                // SAFETY: query-only process open by PID.
                let Ok(handle) =
                    (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) })
                else {
                    return false;
                };
                // SAFETY: `handle` is an owned handle returned by `OpenProcess`.
                let process = unsafe { windows::core::Owned::new(handle) };
                let mut path = [0u16; 1024];
                let mut len = path.len() as u32;
                // SAFETY: `path` buffer and `len` are valid for `QueryFullProcessImageNameW`.
                if unsafe {
                    QueryFullProcessImageNameW(
                        *process,
                        PROCESS_NAME_WIN32,
                        PWSTR(path.as_mut_ptr()),
                        &raw mut len,
                    )
                }
                .is_err()
                {
                    return false;
                }
                Path::new(&String::from_utf16_lossy(&path[..len as usize]))
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("winword.exe"))
            })
            .collect()
    }

    #[cfg(feature = "plugins")]
    fn dump_word_windows(pids: &[u32]) -> String {
        unsafe extern "system" fn cb(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
            // SAFETY: `EnumWindows` passes valid pointer to `(pids, lines)` stack tuple.
            let (target_pids, lines) = unsafe { &mut *(data.0 as *mut (&[u32], Vec<String>)) };
            let pid = word::pid(hwnd);
            if target_pids.contains(&pid) {
                let mut cls = [0u16; 128];
                let mut title = [0u16; 256];
                // SAFETY: bounded buffer for window class query.
                let class_len = unsafe { GetClassNameW(hwnd, &mut cls) } as usize;
                // SAFETY: bounded buffer for window title query.
                let title_len = unsafe { GetWindowTextW(hwnd, &mut title) } as usize;
                // SAFETY: `hwnd` is yielded by `EnumWindows`.
                let vis = unsafe { IsWindowVisible(hwnd) }.as_bool();
                // SAFETY: `hwnd` is yielded by `EnumWindows`.
                let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) };
                lines.push(format!(
                    "pid={pid} hwnd={:?} visible={vis} ex={ex:#x} class={:?} title={:?}",
                    hwnd.0,
                    String::from_utf16_lossy(&cls[..class_len]),
                    String::from_utf16_lossy(&title[..title_len]),
                ));
            }
            windows::core::BOOL(1)
        }
        let mut data = (pids, Vec::<String>::new());
        // SAFETY: synchronous window enumeration with valid callback and data pointer.
        let _ = unsafe { EnumWindows(Some(cb), LPARAM((&raw mut data) as isize)) };
        data.1.join("\n")
    }

    #[cfg(feature = "plugins")]
    fn has_word_preview_child(owner: HWND) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GW_OWNER, GetWindow};
        unsafe extern "system" fn inspect_owned(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
            // SAFETY: `EnumWindows` passes valid pointer to `(owner, found)` stack tuple.
            let (owner, found) = unsafe { &mut *(data.0 as *mut (HWND, bool)) };
            // SAFETY: `hwnd` is yielded by `EnumWindows`.
            let matches_owner = unsafe { GetWindow(hwnd, GW_OWNER) }.ok() == Some(*owner);
            // SAFETY: queries direct `_WwB` child inside `hwnd`.
            let has_wwb = unsafe { FindWindowExW(Some(hwnd), None, w!("_WwB"), None) }.is_ok();
            if matches_owner && has_wwb {
                *found = true;
                return windows::core::BOOL(0);
            }
            windows::core::BOOL(1)
        }
        let mut data = (owner, false);
        // SAFETY: synchronous window enumeration with valid callback and data pointer.
        let _ = unsafe { EnumWindows(Some(inspect_owned), LPARAM((&raw mut data) as isize)) };
        data.1
    }

    #[cfg(feature = "plugins")]
    fn pump_thread_messages() {
        let mut msg = MSG::default();
        loop {
            // SAFETY: dequeues pending message for test windows on this STA thread.
            let has = unsafe { PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE) }.as_bool();
            if !has {
                break;
            }
            // SAFETY: translates message dequeued just above.
            let _ = unsafe { TranslateMessage(&raw const msg) };
            // SAFETY: dispatches message dequeued just above.
            let _ = unsafe { DispatchMessageW(&raw const msg) };
        }
    }

    #[cfg(feature = "plugins")]
    fn create_offscreen_test_host() -> HWND {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WS_VISIBLE,
        };
        // SAFETY: queries virtual screen bounds so test host stays off-screen.
        let off_x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) } - 1000;
        // SAFETY: queries virtual screen bounds so test host stays off-screen.
        let off_y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) } - 1000;
        // SAFETY: STA test thread owns the returned HWND and destroys it before exit.
        unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                None,
                WS_POPUP | WS_VISIBLE,
                off_x,
                off_y,
                720,
                540,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        }
    }

    #[cfg(feature = "plugins")]
    #[test]
    #[ignore = "requires local Microsoft Word previewer"]
    #[expect(
        clippy::too_many_lines,
        reason = "covers normal exit, direct close exit, and Pane/Quick Look handoff race"
    )]
    fn word_preview_leaves_no_process_residue() {
        let docx = if let Some(existing) = std::env::var_os("IRIS_OFFICE_TEST_DOCX") {
            PathBuf::from(existing)
        } else {
            let temp = tempfile::tempdir().unwrap();
            let path = temp.keep().join("sample.docx");
            write_minimal_docx(&path);
            path
        };
        assert_eq!(
            class(&docx).unwrap(),
            WORD_PREVIEWER,
            "Windows .docx preview handler must be Microsoft Word"
        );
        let baseline: std::collections::HashSet<u32> = running_word_pids().into_iter().collect();

        // Scenario 1: close preview (drop tx) while app remains open.
        // Scenario 2: direct app/window close (stop = true + finish_office_previews).
        for direct_exit in [false, true] {
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, rx) = mpsc::channel();
            let (updates, events) = flume::unbounded();
            let (done_tx, done_rx) = flume::bounded(1);
            let parent = create_offscreen_test_host();
            WORKERS.with_borrow_mut(|workers| {
                workers.push((parent.0 as isize, Arc::downgrade(&stop)));
            });
            let worker_stop = Arc::clone(&stop);
            let join = std::thread::spawn(move || {
                run(&rx, &updates, &worker_stop);
                let _ = done_tx.send(());
            });
            tx.send(Command::Show(Request {
                paginate: true,
                parent: parent.0 as isize,
                path: docx.clone(),
                modified: None,
                rect: [0, 0, 720, 540],
            }))
            .unwrap();
            let start = Instant::now();
            let mut rendered = false;
            while start.elapsed() < Duration::from_secs(12) {
                pump_thread_messages();
                while let Ok(update) = events.try_recv() {
                    match update {
                        WorkerUpdate::Pages(_, Some(_))
                        | WorkerUpdate::Status(_, Status::Ready) => {
                            rendered = true;
                        }
                        _ => {}
                    }
                }
                if has_word_preview_child(parent) {
                    rendered = true;
                }
                if rendered {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            if direct_exit {
                stop.store(true, Ordering::Release);
                finish_office_previews();
            } else {
                drop(tx);
                let _ = done_rx.recv_timeout(Duration::from_secs(5));
                word::wait_for_retirements(Instant::now() + Duration::from_secs(4));
            }
            let _ = join.join();
            // SAFETY: destroys test host window created above on this thread.
            unsafe { DestroyWindow(parent).unwrap() };
            if !rendered {
                let pre_diag = running_word_pids();
                panic!(
                    "Word preview never rendered within timeout (direct_exit={direct_exit}) active_pids={pre_diag:?}\n{}",
                    dump_word_windows(&pre_diag)
                );
            }
            let deadline = Instant::now() + Duration::from_secs(4);
            let mut leftover = Vec::new();
            while Instant::now() < deadline {
                leftover = running_word_pids()
                    .into_iter()
                    .filter(|id| !baseline.contains(id))
                    .collect();
                if leftover.is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            assert!(
                leftover.is_empty(),
                "residual WINWORD.EXE processes (direct_exit={direct_exit}): {leftover:?}\n{}",
                dump_word_windows(&leftover)
            );
        }

        // Scenario 3: ownership handoff race across two sessions (e.g. Preview Pane -> Quick Look).
        let stop1 = Arc::new(AtomicBool::new(false));
        let (tx1, rx1) = mpsc::channel();
        let (updates1, events1) = flume::unbounded();
        let (finished_tx, finished_rx) = flume::bounded(1);
        let parent1 = create_offscreen_test_host();
        WORKERS.with_borrow_mut(|workers| {
            workers.push((parent1.0 as isize, Arc::downgrade(&stop1)));
        });
        let worker_stop1 = Arc::clone(&stop1);
        let join1 = std::thread::spawn(move || {
            run(&rx1, &updates1, &worker_stop1);
            let _ = finished_tx.send(());
        });
        tx1.send(Command::Show(Request {
            paginate: true,
            parent: parent1.0 as isize,
            path: docx.clone(),
            modified: None,
            rect: [0, 0, 720, 540],
        }))
        .unwrap();
        let start1 = Instant::now();
        let mut rendered1 = false;
        while start1.elapsed() < Duration::from_secs(12) {
            pump_thread_messages();
            while let Ok(update) = events1.try_recv() {
                if matches!(
                    update,
                    WorkerUpdate::Pages(_, Some(_)) | WorkerUpdate::Status(_, Status::Ready)
                ) {
                    rendered1 = true;
                }
            }
            if has_word_preview_child(parent1) {
                rendered1 = true;
            }
            if rendered1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(rendered1, "Session 1 Word preview never rendered");
        // Drop Session 1 so its Word owner begins retiring, then immediately launch Session 2.
        drop(tx1);
        let _ = finished_rx.recv_timeout(Duration::from_secs(5));
        let _ = join1.join();

        let stop2 = Arc::new(AtomicBool::new(false));
        let (tx2, rx2) = mpsc::channel();
        let (updates2, events2) = flume::unbounded();
        let worker_stop2 = Arc::clone(&stop2);
        let parent2 = create_offscreen_test_host();
        WORKERS.with_borrow_mut(|workers| {
            workers.push((parent2.0 as isize, Arc::downgrade(&stop2)));
        });
        let join2 = std::thread::spawn(move || {
            run(&rx2, &updates2, &worker_stop2);
        });
        tx2.send(Command::Show(Request {
            paginate: true,
            parent: parent2.0 as isize,
            path: docx,
            modified: None,
            rect: [0, 0, 720, 540],
        }))
        .unwrap();
        let start2 = Instant::now();
        let mut rendered2 = false;
        let mut diag2 = Vec::new();
        while start2.elapsed() < Duration::from_secs(12) {
            pump_thread_messages();
            while let Ok(update) = events2.try_recv() {
                match update {
                    WorkerUpdate::Pages(_, Some(_)) | WorkerUpdate::Status(_, Status::Ready) => {
                        rendered2 = true;
                    }
                    WorkerUpdate::Status(_, status) => diag2.push(format!("{status:?}")),
                    WorkerUpdate::Pages(_, None) => {}
                }
            }
            if has_word_preview_child(parent2) {
                rendered2 = true;
            }
            if rendered2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        stop2.store(true, Ordering::Release);
        finish_office_previews();
        let _ = join2.join();
        // SAFETY: destroys first test host window on this thread.
        let _ = unsafe { DestroyWindow(parent2) };
        // SAFETY: destroys second test host window on this thread.
        let _ = unsafe { DestroyWindow(parent1) };
        if !rendered2 {
            let pre_diag = running_word_pids();
            panic!(
                "Session 2 Word preview never rendered during handoff: statuses={diag2:?} active_pids={pre_diag:?}\n{}",
                dump_word_windows(&pre_diag)
            );
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut leftover = Vec::new();
        while Instant::now() < deadline {
            leftover = running_word_pids()
                .into_iter()
                .filter(|id| !baseline.contains(id))
                .collect();
            if leftover.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            leftover.is_empty(),
            "residual WINWORD.EXE processes after handoff race: {leftover:?}\n{}",
            dump_word_windows(&leftover)
        );
    }

    #[gpui::test]
    fn navigation_reports_loading_only_for_matching_active_path(cx: &mut gpui::TestAppContext) {
        let nav = Navigation::default();
        let target = PathBuf::from(r"C:\docs\report.docx");
        let other = PathBuf::from(r"C:\docs\other.docx");
        assert!(!cx.update(|cx| nav.is_loading(&target, cx)));

        let session = cx.update(|cx| {
            cx.new(|_| Session {
                last: Some(Request {
                    paginate: true,
                    parent: 0,
                    path: target.clone(),
                    modified: None,
                    rect: [0, 0, 100, 100],
                }),
                tx: None,
                pages: None,
                status: Some(Status::Loading),
                pane: None,
                _quit: gpui::Subscription::new(|| {}),
            })
        });
        *nav.session.borrow_mut() = Some(session.downgrade());

        assert!(cx.update(|cx| nav.is_loading(&target, cx)));
        assert!(!cx.update(|cx| nav.is_loading(&other, cx)));

        cx.update(|cx| {
            session.update(cx, |s, _| s.status = Some(Status::Ready));
        });
        assert!(!cx.update(|cx| nav.is_loading(&target, cx)));

        cx.update(|cx| {
            session.update(cx, |s, _| s.status = Some(Status::Unavailable));
        });
        assert!(!cx.update(|cx| nav.is_loading(&target, cx)));
    }
}
