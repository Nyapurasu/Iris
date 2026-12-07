//! Temporarily use an installed English layout on the launcher's UI thread.
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::Input::{
        Ime::{
            IME_CMODE_FULLSHAPE, IME_CMODE_NATIVE, IME_CONVERSION_MODE, IME_SENTENCE_MODE,
            ImmGetContext, ImmGetConversionStatus, ImmGetOpenStatus, ImmReleaseContext,
            ImmSetConversionStatus, ImmSetOpenStatus,
        },
        KeyboardAndMouse::{
            ACTIVATE_KEYBOARD_LAYOUT_FLAGS, ActivateKeyboardLayout, GetKeyboardLayout,
            GetKeyboardLayoutList, HKL,
        },
    },
    UI::WindowsAndMessaging::{
        GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, IsWindow,
        PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_INPUTLANGCHANGEREQUEST,
    },
};

#[derive(Clone, Copy)]
pub(crate) struct PreviousLayout {
    foreground: HWND,
    focus: HWND,
    thread_id: u32,
    layout: HKL,
}

impl PreviousLayout {
    pub(crate) fn capture() -> Option<Self> {
        // SAFETY: this query has no pointer parameters.
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.0.is_null() {
            return None;
        }
        // SAFETY: foreground is the HWND returned by Windows.
        let thread_id = unsafe { GetWindowThreadProcessId(foreground, None) };
        (thread_id != 0).then(|| Self {
            foreground,
            focus: focused_window(foreground, thread_id),
            thread_id,
            // SAFETY: thread_id comes from the foreground window.
            layout: unsafe { GetKeyboardLayout(thread_id) },
        })
    }

    fn restore(self, launcher: HWND) {
        // An IME can switch between native and Latin input without changing its HKL.
        if is_english(self.layout) {
            return;
        }
        // SAFETY: this query has no pointer parameters.
        let active = unsafe { GetForegroundWindow() };
        let (target, thread_id) = if !active.0.is_null() && active != launcher {
            // SAFETY: active is the HWND returned by Windows.
            let thread_id = unsafe { GetWindowThreadProcessId(active, None) };
            (focused_window(active, thread_id), thread_id)
        } else {
            (self.focus, self.thread_id)
        };
        let target = if is_window(target) {
            target
        } else {
            self.foreground
        };
        if thread_id == 0 || !is_window(target) {
            return;
        }
        // SAFETY: thread_id comes from the target or captured foreground window.
        let current = unsafe { GetKeyboardLayout(thread_id) };
        let layout = LPARAM(self.layout.0 as isize);
        let mut result = 0;
        // SAFETY: target was verified and the result slot lives through the bounded call.
        let sent = unsafe {
            SendMessageTimeoutW(
                target,
                WM_INPUTLANGCHANGEREQUEST,
                WPARAM(0),
                layout,
                SMTO_ABORTIFHUNG,
                100,
                Some(&raw mut result),
            )
        };
        if sent.0 != 0
            && current != self.layout
            // SAFETY: thread_id is the same one queried above.
            && unsafe { GetKeyboardLayout(thread_id) } == self.layout
        {
            return;
        }
        // Some apps apply the request only when it is queued.
        // SAFETY: this system message passes the keyboard layout handle by value.
        if unsafe { PostMessageW(Some(target), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), layout) }
            .is_err()
        {
            log::warn!("Launcher: input-layout restoration failed");
        }
    }
}

fn focused_window(foreground: HWND, thread_id: u32) -> HWND {
    let mut info = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    if thread_id != 0
        // SAFETY: info is initialized with its size and is writable.
        && unsafe { GetGUIThreadInfo(thread_id, &raw mut info) }.is_ok()
        && !info.hwndFocus.0.is_null()
    {
        info.hwndFocus
    } else {
        foreground
    }
}

fn is_window(window: HWND) -> bool {
    // SAFETY: this query accepts arbitrary HWND values.
    unsafe { IsWindow(Some(window)) }.as_bool()
}

fn is_english(layout: HKL) -> bool {
    // The low ten bits of LANGID identify the primary language (LANG_ENGLISH).
    layout.0.addr() & 0x3ff == 9
}

fn activate(layout: HKL) -> bool {
    // SAFETY: the layout comes from a Windows query. No process-wide flag is used.
    unsafe { ActivateKeyboardLayout(layout, ACTIVATE_KEYBOARD_LAYOUT_FLAGS(0)) }.is_ok()
}

fn activate_english() -> Option<HKL> {
    // SAFETY: a null output requests the number of installed keyboard layouts.
    let count = usize::try_from(unsafe { GetKeyboardLayoutList(None) }).ok()?;
    let mut layouts = vec![HKL::default(); count];
    // SAFETY: the slice is writable and the binding passes its length to Windows.
    let read = usize::try_from(unsafe { GetKeyboardLayoutList(Some(&mut layouts)) }).ok()?;
    layouts
        .into_iter()
        .take(read)
        .find(|h| is_english(*h))
        .filter(|h| activate(*h))
}

struct ImeSnapshot {
    changed: bool,
    was_open: bool,
    conversion: Option<(IME_CONVERSION_MODE, IME_SENTENCE_MODE)>,
}

impl ImeSnapshot {
    fn enter(window: HWND) -> Option<Self> {
        // SAFETY: invoked after activation on the UI thread that owns the HWND.
        let context = unsafe { ImmGetContext(window) };
        if context.0.is_null() {
            return None;
        }
        // SAFETY: the context belongs to the live launcher window.
        let was_open = unsafe { ImmGetOpenStatus(context) }.as_bool();
        let mut mode = IME_CONVERSION_MODE::default();
        let mut sentence = IME_SENTENCE_MODE::default();
        // SAFETY: the context is live and both output pointers are writable.
        let conversion = unsafe {
            ImmGetConversionStatus(context, Some(&raw mut mode), Some(&raw mut sentence))
        }
        .as_bool()
        .then_some((mode, sentence));
        // SAFETY: the context stays live until released below.
        let closed = was_open && unsafe { ImmSetOpenStatus(context, false) }.as_bool();
        // SAFETY: read the open state from the same live context.
        let mut changed = closed && !unsafe { ImmGetOpenStatus(context) }.as_bool();
        if was_open && !changed && conversion.is_some() {
            let native = IME_CMODE_NATIVE.0 | IME_CMODE_FULLSHAPE.0;
            if mode.0 & native != 0
                // SAFETY: the mode values come from this context with the native flags cleared.
                && unsafe {
                    ImmSetConversionStatus(context, IME_CONVERSION_MODE(mode.0 & !native), sentence)
                }
                .as_bool()
            {
                // SAFETY: read back into the same valid output slots.
                changed = unsafe {
                    ImmGetConversionStatus(context, Some(&raw mut mode), Some(&raw mut sentence))
                }
                .as_bool()
                    && mode.0 & native == 0;
            }
        }
        // SAFETY: the context was acquired from this HWND and is released exactly once.
        let _ = unsafe { ImmReleaseContext(window, context) };
        if was_open && !changed {
            log::warn!("Launcher: Windows IME remained open after requesting English mode");
        }
        Some(Self {
            changed,
            was_open,
            conversion,
        })
    }

    fn restore(&self, window: HWND) {
        if !is_window(window) {
            return;
        }
        // SAFETY: reacquire the context after restoring the original layout.
        let context = unsafe { ImmGetContext(window) };
        if context.0.is_null() {
            return;
        }
        if let Some((mode, sentence)) = self.conversion {
            // SAFETY: these values were saved from the original layout.
            let _ = unsafe { ImmSetConversionStatus(context, mode, sentence) };
        }
        // SAFETY: the context remains live until it is released below.
        let _ = unsafe { ImmSetOpenStatus(context, self.was_open) };
        // SAFETY: release the context obtained from the same HWND.
        let _ = unsafe { ImmReleaseContext(window, context) };
    }
}

pub(crate) struct EnglishMode {
    window: HWND,
    original: HKL,
    english: Option<HKL>,
    ime: Option<ImeSnapshot>,
    previous: Option<PreviousLayout>,
}

impl EnglishMode {
    pub(crate) fn enter(
        hwnd: crate::shell::WindowRef,
        previous: Option<PreviousLayout>,
    ) -> Option<Self> {
        let window = HWND(hwnd.raw() as *mut _);
        // SAFETY: zero is the query for the calling UI thread.
        let original = unsafe { GetKeyboardLayout(0) };
        let ime = ImeSnapshot::enter(window);
        let english = (!is_english(original)).then(activate_english).flatten();
        (ime.as_ref().is_some_and(|ime| ime.changed) || english.is_some()).then(|| Self {
            window,
            original,
            english,
            ime,
            previous,
        })
    }
}

impl Drop for EnglishMode {
    fn drop(&mut self) {
        // SAFETY: the launcher drops the guard on its UI thread.
        let current = unsafe { GetKeyboardLayout(0) };
        let owns_layout = self.english == Some(current);
        let restored = owns_layout && activate(self.original);
        if owns_layout && !restored {
            log::warn!("Launcher: failed to restore the previous keyboard layout");
        }
        if (self.english.is_none() || current == self.original || restored)
            && let Some(ime) = &self.ime
        {
            ime.restore(self.window);
        }
        if let Some(previous) = self.previous {
            previous.restore(self.window);
        }
    }
}
