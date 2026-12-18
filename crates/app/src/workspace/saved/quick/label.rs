//! Keep the outgoing label until its width and opacity reach zero.
use crate::{motion, theme};
use gpui::{App, Pixels, Window};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(in crate::workspace) struct LabelMotion {
    transition: Option<Transition>,
}

struct Transition {
    name: Option<String>,
    size: Pixels,
    from: (Pixels, f32),
    to: (Pixels, f32),
    started: Instant,
}

impl Transition {
    fn sample(&self, now: Instant) -> (Pixels, f32) {
        let t = motion::progress(
            now.saturating_duration_since(self.started),
            Duration::from_millis(190),
        );
        if t >= 1. || self.from == self.to {
            return self.to;
        }
        let t = motion::ease_out_soft(t);
        (
            self.from.0 + (self.to.0 - self.from.0) * t,
            self.from.1 + (self.to.1 - self.from.1) * t,
        )
    }
}

pub(in crate::workspace) struct Frame {
    pub(in crate::workspace) width: Pixels,
    pub(super) opacity: f32,
    pub(super) name: Option<String>,
}

impl LabelMotion {
    pub(in crate::workspace) fn frame(
        &mut self,
        name: Option<&str>,
        window: &Window,
        cx: &App,
    ) -> Frame {
        let now = cx.background_executor().now();
        let size = theme::fs_12();
        let previous = self.transition.as_ref();
        if let Some(old) = previous
            && old.size == size
            && (old.to.1 > 0.) == name.is_some()
            && (name.is_none() || old.name.as_deref() == name)
        {
            return old.frame(now, window);
        }
        let to = if let Some(text) = name {
            let run = gpui::TextRun {
                len: text.len(),
                font: theme::ui_font_at(gpui::FontWeight::NORMAL),
                color: gpui::Hsla::default(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let width = window
                .text_system()
                .shape_line(text.to_owned().into(), size, &[run], None)
                .width
                .ceil();
            (
                (width + theme::s_8() * 2. + theme::icon() + theme::s_6())
                    .min(theme::scaled_px(180.)),
                1.,
            )
        } else {
            (theme::h_ctl_sm(), 0.)
        };
        let transition = Transition {
            name: name
                .map(str::to_owned)
                .or_else(|| previous.and_then(|old| old.name.clone())),
            size,
            from: previous.map_or(to, |old| old.sample(now)),
            to,
            started: now,
        };
        self.transition.insert(transition).frame(now, window)
    }
}

impl Transition {
    fn frame(&self, now: Instant, window: &Window) -> Frame {
        let (width, opacity) = self.sample(now);
        if (width, opacity) != self.to {
            window.request_animation_frame();
        }
        Frame {
            width,
            opacity,
            name: self.name.clone(),
        }
    }
}
