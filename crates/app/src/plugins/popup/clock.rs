use crate::platform::plugins::popup::{LocalTime, local_now};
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
                    60 - u64::from(now.second.min(59))
                };
                cx.background_executor()
                    .timer(Duration::from_millis(
                        seconds * 1000 - u64::from(now.millisecond.min(999)),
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
pub(super) fn formatted(mode: u8, now: LocalTime) -> String {
    let twelve = matches!(mode, 2 | 4 | 6 | 8);
    let hour = if twelve {
        (now.hour + 11) % 12 + 1
    } else {
        now.hour
    };
    let date = if matches!(mode, 3 | 4 | 7 | 8) {
        format!("{:04}-{:02}-{:02}  ", now.year, now.month, now.day)
    } else {
        String::new()
    };
    let seconds = if mode >= 5 {
        format!(":{:02}", now.second)
    } else {
        String::new()
    };
    let suffix = if !twelve {
        ""
    } else if now.hour < 12 {
        " AM"
    } else {
        " PM"
    };
    format!("{date}{hour:02}:{:02}{seconds}{suffix}", now.minute)
}
impl Render for Clock {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(formatted(self.mode, local_now()))
    }
}
