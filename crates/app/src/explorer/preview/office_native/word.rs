//! A Word preview can leave an empty automation frame after Unload. Never
//! close an existing instance or a document window. Only request a normal
//! close of the blank frame of the server created by this activation.
use super::*;
use parking_lot::{Condvar, Mutex};
use std::collections::HashSet;
use std::sync::{Arc, OnceLock, Weak, atomic::AtomicUsize};
use windows::Win32::{
    Foundation::{FILETIME, HANDLE, WAIT_OBJECT_0},
    System::{
        ProcessStatus::EnumProcesses,
        Threading::{
            GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
            WaitForSingleObject,
        },
    },
};
use windows::core::{BOOL, Owned};

fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

pub(super) fn pid(hwnd: HWND) -> u32 {
    let mut id = 0;
    // SAFETY: a stale handle simply yields no process.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut id)) };
    id
}

fn created(process: HANDLE) -> Option<u64> {
    let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: live query handle and four distinct out parameters.
    unsafe {
        GetProcessTimes(
            process,
            &raw mut start,
            &raw mut end,
            &raw mut kernel,
            &raw mut user,
        )
    }
    .ok()?;
    Some(ticks(start))
}

fn is_winword(process: HANDLE) -> bool {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: valid process handle and writable path buffer.
    if unsafe {
        QueryFullProcessImageNameW(
            process,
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
        .is_some_and(|name| name.eq_ignore_ascii_case("winword.exe"))
}

pub(super) struct Snapshot(HashSet<(u32, u64)>);

impl Snapshot {
    pub(super) fn capture() -> Self {
        let mut pids = vec![0u32; 4096];
        let mut used = 0u32;
        let bytes = u32::try_from(pids.len() * std::mem::size_of::<u32>()).unwrap_or(u32::MAX);
        // SAFETY: `pids` is writable for `bytes` bytes; `used` is a valid out pointer.
        if unsafe { EnumProcesses(pids.as_mut_ptr(), bytes, &raw mut used) }.is_err() {
            return Self(HashSet::new());
        }
        pids.truncate(used as usize / std::mem::size_of::<u32>());
        let mut live = HashSet::new();
        for id in pids {
            if id == 0 {
                continue;
            }
            // SAFETY: query access only.
            let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) })
            else {
                continue;
            };
            // SAFETY: `handle` is an owned handle returned by `OpenProcess`.
            let process = unsafe { Owned::new(handle) };
            if is_winword(*process)
                && let Some(start) = created(*process)
            {
                live.insert((id, start));
            }
        }
        Self(live)
    }
}

#[derive(Default)]
struct ChildSearch {
    wwb_pid: Option<u32>,
    word_pid: Option<u32>,
}

unsafe extern "system" fn find_word_child(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: EnumChildWindows runs synchronously with `ChildSearch` below.
    let found = unsafe { &mut *(data.0 as *mut ChildSearch) };
    let id = pid(hwnd);
    if id == 0 {
        return BOOL(1);
    }
    let mut class = [0u16; 64];
    // SAFETY: bounded buffer for window class.
    let n = unsafe { GetClassNameW(hwnd, &mut class) };
    if n > 0
        && class[..n as usize]
            .iter()
            .copied()
            .eq("_WwB".encode_utf16())
    {
        found.wwb_pid = Some(id);
        return BOOL(0);
    }
    if found.word_pid.is_none() && id != std::process::id() {
        // SAFETY: query access only.
        if let Ok(handle) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) } {
            // SAFETY: `handle` is an owned handle returned by `OpenProcess`.
            let process = unsafe { Owned::new(handle) };
            if is_winword(*process) {
                found.word_pid = Some(id);
            }
        }
    }
    BOOL(1)
}

fn find_word_pid(host: HWND) -> Option<u32> {
    let mut search = ChildSearch::default();
    // SAFETY: EnumChildWindows completes before returning; `search` stays valid on stack.
    let _ = unsafe {
        EnumChildWindows(
            Some(host),
            Some(find_word_child),
            LPARAM((&raw mut search) as isize),
        )
    };
    search.wwb_pid.or(search.word_pid)
}

fn is_blank_word_title(title: &[u16]) -> bool {
    let text = String::from_utf16_lossy(title);
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("Word")
        || trimmed.eq_ignore_ascii_case("Microsoft Word")
    {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.ends_with(" - word") || lower.ends_with(" - microsoft word") {
        return false;
    }
    for prefix in ["microsoft word", "word"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            return rest.starts_with(" (")
                || rest.starts_with(" [")
                || rest.starts_with(" -")
                || rest.starts_with(" \u{2013}")
                || rest.starts_with(" \u{2014}");
        }
    }
    false
}

fn is_ignorable_helper_window(hwnd: HWND, class: &[u16]) -> bool {
    let name = String::from_utf16_lossy(class);
    if matches!(
        name.as_str(),
        "MSCTFIME UI" | "Default IME" | "CiceroUIWndFrame" | "tooltips_class32"
    ) {
        return true;
    }
    // SAFETY: `hwnd` came from synchronous `EnumWindows`.
    let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return true;
    }
    let mut rect = RECT::default();
    // SAFETY: stack RECT pointer is valid.
    unsafe { GetWindowRect(hwnd, &raw mut rect) }.is_ok()
        && (rect.right <= rect.left || rect.bottom <= rect.top)
}

#[derive(Debug, PartialEq, Eq)]
enum FrameState {
    UserVisible,
    HiddenDocument,
    Idle(Vec<HWND>),
    Empty,
}

#[derive(Default)]
struct Frames {
    pid: u32,
    blanks: Vec<HWND>,
    user_visible: bool,
    hidden_document: bool,
}

impl Frames {
    fn state(&self) -> FrameState {
        if self.user_visible {
            FrameState::UserVisible
        } else if self.hidden_document {
            FrameState::HiddenDocument
        } else if self.blanks.is_empty() {
            FrameState::Empty
        } else {
            FrameState::Idle(self.blanks.clone())
        }
    }
}

unsafe extern "system" fn inspect(hwnd: HWND, data: LPARAM) -> BOOL {
    // SAFETY: EnumWindows runs synchronously with the Frames pointer below.
    let frames = unsafe { &mut *(data.0 as *mut Frames) };
    if pid(hwnd) == frames.pid {
        let mut class = [0u16; 64];
        // SAFETY: `hwnd` comes from EnumWindows and `class` is a bounded buffer.
        let n = unsafe { GetClassNameW(hwnd, &mut class) };
        if n == 0 {
            frames.user_visible = true;
            return BOOL(1);
        }
        let class_slice = &class[..n as usize];
        // SAFETY: `hwnd` comes from EnumWindows.
        let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        if class_slice.iter().copied().eq("OpusApp".encode_utf16()) {
            if visible {
                frames.user_visible = true;
            }
            let mut title = [0u16; 256];
            // SAFETY: `hwnd` comes from EnumWindows and `title` is a bounded buffer.
            let len = unsafe { GetWindowTextW(hwnd, &mut title) };
            if is_blank_word_title(&title[..len as usize]) {
                frames.blanks.push(hwnd);
            } else if !visible {
                frames.hidden_document = true;
            }
        } else if visible && !is_ignorable_helper_window(hwnd, class_slice) {
            frames.user_visible = true;
        }
    }
    BOOL(1)
}

fn frame_state(id: u32) -> FrameState {
    let mut state = Frames {
        pid: id,
        ..Default::default()
    };
    // SAFETY: callback does not retain stack reference.
    if unsafe { EnumWindows(Some(inspect), LPARAM((&raw mut state) as isize)) }.is_err() {
        return FrameState::UserVisible;
    }
    state.state()
}

pub(super) struct Owner {
    pid: u32,
    start: u64,
}

// Multiple panes can share a Word server. The last handler releases it.
static OWNERS: Mutex<Vec<Weak<Owner>>> = Mutex::new(Vec::new());
static PENDING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());
static SPAWNED: OnceLock<Mutex<HashSet<(u32, u64)>>> = OnceLock::new();
static OPENING: AtomicUsize = AtomicUsize::new(0);

pub(super) struct OpeningGuard;

impl OpeningGuard {
    pub(super) fn enter() -> Self {
        OPENING.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for OpeningGuard {
    fn drop(&mut self) {
        OPENING.fetch_sub(1, Ordering::AcqRel);
    }
}

fn is_opening() -> bool {
    OPENING.load(Ordering::Acquire) > 0
}

pub(super) fn has_pending_retirements() -> bool {
    *PENDING.0.lock() > 0
}

fn spawned() -> &'static Mutex<HashSet<(u32, u64)>> {
    SPAWNED.get_or_init(|| Mutex::new(HashSet::new()))
}

fn is_spawned(id: u32, start: u64) -> bool {
    spawned().lock().contains(&(id, start))
}

fn record_spawned(id: u32, start: u64) {
    spawned().lock().insert((id, start));
}

fn forget_spawned(id: u32, start: u64) {
    spawned().lock().remove(&(id, start));
}

struct PendingGuard;

impl PendingGuard {
    fn enter() -> Self {
        let mut count = PENDING.0.lock();
        *count += 1;
        Self
    }
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        {
            let mut count = PENDING.0.lock();
            *count = count.saturating_sub(1);
        }
        PENDING.1.notify_all();
    }
}

pub(super) fn wait_for_retirements(deadline: Instant) {
    let (lock, cv) = &PENDING;
    let mut count = lock.lock();
    while *count > 0 {
        if Instant::now() >= deadline {
            break;
        }
        if cv.wait_until(&mut count, deadline).timed_out() {
            break;
        }
    }
}

fn is_owned_live(pid: u32, start: u64) -> bool {
    let mut owners = OWNERS.lock();
    owners.retain(|w| w.strong_count() != 0);
    owners
        .iter()
        .filter_map(Weak::upgrade)
        .any(|o| o.pid == pid && o.start == start)
}

impl Owner {
    pub(super) fn capture(host: HWND, before: &Snapshot) -> Option<Arc<Self>> {
        let mut id = find_word_pid(host);
        if id.is_none() {
            for _ in 0..3 {
                std::thread::sleep(Duration::from_millis(20));
                id = find_word_pid(host);
                if id.is_some() {
                    break;
                }
            }
        }
        let id = if let Some(id) = id {
            id
        } else {
            let after = Snapshot::capture();
            let mut new_candidates = Vec::new();
            for &(pid, start) in &after.0 {
                if !before.0.contains(&(pid, start)) {
                    new_candidates.push(pid);
                }
            }
            if new_candidates.len() == 1 {
                new_candidates[0]
            } else {
                return None;
            }
        };
        // SAFETY: query access only.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()? };
        // SAFETY: `handle` is an owned handle returned by `OpenProcess`.
        let process = unsafe { Owned::new(handle) };
        if !is_winword(*process) {
            return None;
        }
        let start = created(*process)?;
        let owner = {
            let mut owners = OWNERS.lock();
            owners.retain(|w| w.strong_count() != 0);
            if let Some(owner) = owners
                .iter()
                .filter_map(Weak::upgrade)
                .find(|o| o.pid == id && o.start == start)
            {
                return Some(owner);
            }
            if before.0.contains(&(id, start)) && !is_spawned(id, start) {
                return None;
            }
            record_spawned(id, start);
            let owner = Arc::new(Self { pid: id, start });
            owners.push(Arc::downgrade(&owner));
            owner
        };
        Some(owner)
    }

    pub(super) fn capture_new_orphan(before: &Snapshot) -> Vec<Arc<Self>> {
        let after = Snapshot::capture();
        let mut orphans = Vec::new();
        let mut owners = OWNERS.lock();
        owners.retain(|w| w.strong_count() != 0);
        for &(id, start) in &after.0 {
            if before.0.contains(&(id, start)) {
                continue;
            }
            if owners
                .iter()
                .filter_map(Weak::upgrade)
                .any(|o| o.pid == id && o.start == start)
            {
                continue;
            }
            record_spawned(id, start);
            let owner = Arc::new(Self { pid: id, start });
            owners.push(Arc::downgrade(&owner));
            orphans.push(owner);
        }
        drop(owners);
        orphans
    }
}

fn terminate_spawned_word(id: u32, start: u64) {
    if is_opening() || !is_spawned(id, start) || is_owned_live(id, start) {
        return;
    }
    // SAFETY: query + wait + terminate rights requested only after ownership verification.
    let Ok(handle) = (unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
            false,
            id,
        )
    }) else {
        forget_spawned(id, start);
        return;
    };
    // SAFETY: `handle` is an owned handle returned by `OpenProcess`.
    let process = unsafe { Owned::new(handle) };
    if created(*process) != Some(start) || !is_winword(*process) {
        forget_spawned(id, start);
        return;
    }
    if is_owned_live(id, start) {
        return;
    }
    if !matches!(frame_state(id), FrameState::Idle(_) | FrameState::Empty) {
        return;
    }
    // SAFETY: verified idle/empty Iris-spawned Word server with no live preview owners.
    if unsafe { TerminateProcess(*process, 0) }.is_ok() {
        // SAFETY: valid process handle with SYNCHRONIZE right.
        let _ = unsafe { WaitForSingleObject(*process, 800) };
    }
    forget_spawned(id, start);
}

fn retire_process(id: u32, start: u64, _guard: PendingGuard) {
    // SAFETY: query + wait rights first; termination happens only after re-verification.
    let Ok(handle) = (unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            id,
        )
    }) else {
        forget_spawned(id, start);
        return;
    };
    // SAFETY: `handle` is an owned handle returned by `OpenProcess`.
    let process = unsafe { Owned::new(handle) };
    if created(*process) != Some(start) || !is_winword(*process) {
        forget_spawned(id, start);
        return;
    }
    let mut idle_started = Instant::now();
    let mut deadline = idle_started + Duration::from_millis(3600);
    let hard_deadline = Instant::now() + Duration::from_secs(15);
    let mut attempts = 0usize;
    while Instant::now() < deadline {
        // SAFETY: valid process handle with SYNCHRONIZE right.
        if unsafe { WaitForSingleObject(*process, 50) } == WAIT_OBJECT_0 {
            forget_spawned(id, start);
            return;
        }
        if is_owned_live(id, start) {
            return;
        }
        if created(*process) != Some(start) {
            forget_spawned(id, start);
            return;
        }
        if is_opening() {
            idle_started = Instant::now();
            deadline = (idle_started + Duration::from_millis(3600)).min(hard_deadline);
            attempts = 0;
            continue;
        }
        match frame_state(id) {
            FrameState::UserVisible => {
                forget_spawned(id, start);
                return;
            }
            FrameState::HiddenDocument => {
                if idle_started.elapsed() >= Duration::from_millis(1500) {
                    forget_spawned(id, start);
                    return;
                }
            }
            FrameState::Idle(frames) => {
                let due = match attempts {
                    0 => Duration::from_millis(80),
                    1 => Duration::from_millis(400),
                    2 => Duration::from_millis(950),
                    3 => Duration::from_millis(1500),
                    _ => Duration::MAX,
                };
                if idle_started.elapsed() >= due {
                    for frame in frames {
                        // SAFETY: recheck process and visibility before requesting normal close.
                        let invisible = unsafe { !IsWindowVisible(frame).as_bool() };
                        if pid(frame) == id && invisible {
                            // SAFETY: normal close request for verified idle hidden frame.
                            let _ = unsafe {
                                PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))
                            };
                        }
                    }
                    attempts += 1;
                }
                if idle_started.elapsed() >= Duration::from_millis(2200) {
                    terminate_spawned_word(id, start);
                    return;
                }
            }
            FrameState::Empty => {
                if idle_started.elapsed() >= Duration::from_millis(2200) {
                    terminate_spawned_word(id, start);
                    return;
                }
            }
        }
    }
    if !is_owned_live(id, start) {
        forget_spawned(id, start);
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let id = self.pid;
        let start = self.start;
        let guard = PendingGuard::enter();
        if std::thread::Builder::new()
            .name("word-retire".into())
            .spawn(move || retire_process(id, start, guard))
            .is_err()
        {
            retire_process(id, start, PendingGuard::enter());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn blank_title_matches_only_empty_or_bare_word_names() {
        assert!(is_blank_word_title(&utf16("")));
        assert!(is_blank_word_title(&utf16("Word")));
        assert!(is_blank_word_title(&utf16("word")));
        assert!(is_blank_word_title(&utf16("Microsoft Word")));
        assert!(is_blank_word_title(&utf16(
            "Word (Product Activation Failed)"
        )));
        assert!(is_blank_word_title(&utf16(
            "Microsoft Word (Unlicensed Product)"
        )));
        assert!(!is_blank_word_title(&utf16("Report.docx - Word")));
        assert!(!is_blank_word_title(&utf16("Document1 - Microsoft Word")));
        assert!(!is_blank_word_title(&utf16("Word (1).docx - Word")));
    }

    #[test]
    fn frame_state_tracks_all_four_states_and_precedence() {
        let mut frames = Frames::default();
        assert_eq!(frames.state(), FrameState::Empty);
        frames.blanks.push(HWND::default());
        assert_eq!(frames.state(), FrameState::Idle(vec![HWND::default()]));
        frames.hidden_document = true;
        assert_eq!(frames.state(), FrameState::HiddenDocument);
        frames.user_visible = true;
        assert_eq!(frames.state(), FrameState::UserVisible);
    }

    #[test]
    fn spawned_registry_tracks_and_forgets_instances() {
        let key = (u32::MAX - 7, 987_654_321_u64);
        assert!(!is_spawned(key.0, key.1));
        record_spawned(key.0, key.1);
        assert!(is_spawned(key.0, key.1));
        forget_spawned(key.0, key.1);
        assert!(!is_spawned(key.0, key.1));
    }

    #[test]
    fn opening_guard_toggles_and_restores_state() {
        assert!(!is_opening());
        {
            let _guard = OpeningGuard::enter();
            assert!(is_opening());
        }
        assert!(!is_opening());
    }

    #[test]
    fn wait_for_retirements_returns_at_once_when_idle() {
        let started = Instant::now();
        wait_for_retirements(started + Duration::from_secs(2));
        assert!(started.elapsed() < Duration::from_millis(200));
    }
}
