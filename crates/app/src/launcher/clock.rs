use gpui::{Context, IntoElement, Render, div, prelude::*};
use std::time::Duration;
pub(super) struct Clock {
    mode: u8,
}

impl Clock {
    pub(super) fn new(mode: u8, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                let now = local_now();
                let seconds = if mode >= 5 {
                    1
                } else {
                    60 - u64::from(now.wSecond.min(59))
                };
                cx.background_executor()
                    .timer(Duration::from_millis(
                        seconds * 1000 - u64::from(now.wMilliseconds.min(999)),
                    ))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { mode }
    }
}
fn local_now() -> windows::Win32::Foundation::SYSTEMTIME {
    // SAFETY: Windows returns a plain SYSTEMTIME by value.
    unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }
}
pub(super) fn formatted(mode: u8, now: windows::Win32::Foundation::SYSTEMTIME) -> String {
    let twelve = matches!(mode, 2 | 4 | 6 | 8);
    let hour = if twelve {
        (now.wHour + 11) % 12 + 1
    } else {
        now.wHour
    };
    let date = if matches!(mode, 3 | 4 | 7 | 8) {
        format!("{:04}-{:02}-{:02}  ", now.wYear, now.wMonth, now.wDay)
    } else {
        String::new()
    };
    let seconds = if mode >= 5 {
        format!(":{:02}", now.wSecond)
    } else {
        String::new()
    };
    let suffix = if !twelve {
        ""
    } else if now.wHour < 12 {
        " AM"
    } else {
        " PM"
    };
    format!("{date}{hour:02}:{:02}{seconds}{suffix}", now.wMinute)
}
impl Render for Clock {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(formatted(self.mode, local_now()))
    }
}
