use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, Global, Window, WindowId, div, prelude::*};
use iris_core::format::format_size;
use parking_lot::Mutex;
use rust_i18n::t;

use crate::explorer::NotificationProgress;
use crate::theme;

#[derive(Clone, Copy)]
enum Stage {
    Starting,
    Downloading { bytes: u64, total: u64, rate: u64 },
    Installing,
    Finished { success: bool, at: Instant },
}

#[derive(Clone)]
pub(super) struct Install(Arc<Mutex<Stage>>);

impl Install {
    pub(super) fn download(&self, size: u64) -> impl FnMut(u64) + '_ {
        let mut sample = None;
        move |bytes| {
            let now = Instant::now();
            let rate = match sample {
                Some((then, prev)) if bytes >= prev => {
                    let elapsed = now.duration_since(then);
                    if elapsed < Duration::from_millis(200) && bytes < size {
                        return;
                    }
                    (bytes.saturating_sub(prev) as f64 / elapsed.as_secs_f64().max(0.001)) as u64
                }
                _ => 0,
            };
            sample = Some((now, bytes));
            *self.0.lock() = Stage::Downloading {
                bytes,
                total: size,
                rate,
            };
        }
    }

    pub(super) fn installing(&self) {
        *self.0.lock() = Stage::Installing;
    }

    pub(super) fn finish(&self, success: bool) {
        *self.0.lock() = Stage::Finished {
            success,
            at: Instant::now(),
        };
    }
}

#[derive(Default)]
struct Notices(HashMap<&'static str, (Option<WindowId>, &'static str, Install)>);
impl Global for Notices {}

pub(super) fn begin(id: &'static str, title: &'static str, cx: &mut App) -> Install {
    let reporter = Install(Arc::new(Mutex::new(Stage::Starting)));
    let owner = cx.active_window().map(|handle| handle.window_id());
    cx.default_global::<Notices>()
        .0
        .insert(id, (owner, title, reporter.clone()));
    cx.refresh_windows();

    let worker = reporter.clone();
    cx.spawn(async move |cx| {
        loop {
            let stage = *worker.0.lock();
            let expired = matches!(stage, Stage::Finished { at, .. } if at.elapsed() >= Duration::from_secs(5));
            let current = cx.update(|cx| {
                let notices = &mut cx.global_mut::<Notices>().0;
                if !notices.get(id).is_some_and(|(_, _, notice)| Arc::ptr_eq(&notice.0, &worker.0)) {
                    return false;
                }
                if expired {
                    notices.remove(id);
                }
                cx.refresh_windows();
                !expired
            });
            if !current {
                break;
            }
            cx.background_executor().timer(Duration::from_millis(250)).await;
        }
    }).detach();
    reporter
}

pub(crate) fn render(window: &Window, cx: &App) -> Option<AnyElement> {
    let notices = cx.try_global::<Notices>()?;
    let window_id = window.window_handle().window_id();
    let mut cards: Vec<_> = notices
        .0
        .iter()
        .filter_map(|(&id, &(owner, title, ref install))| {
            let here = owner == Some(window_id)
                || (owner.is_none_or(|owner| {
                    !cx.windows()
                        .iter()
                        .any(|handle| handle.window_id() == owner)
                }) && window.is_window_active());
            here.then(|| (id, title, *install.0.lock()))
        })
        .collect();
    if cards.is_empty() {
        return None;
    }
    cards.sort_by_key(|(id, _, _)| *id);
    Some(crate::motion::corner_card_at_priority(
        div().flex().flex_col().gap(theme::s_8()).children(
            cards
                .into_iter()
                .map(|(id, title, stage)| card(id, title, stage)),
        ),
        // An install normally starts inside the settings dialog.
        6,
    ))
}

fn card(id: &'static str, title: &'static str, stage: Stage) -> AnyElement {
    let title = t!(title);
    let (label, progress, failure) = match stage {
        Stage::Starting => (
            t!("extensions.checking"),
            NotificationProgress::Indeterminate,
            false,
        ),
        Stage::Installing => (
            t!("extensions.installing"),
            NotificationProgress::Indeterminate,
            false,
        ),
        Stage::Downloading { bytes, total, rate } => {
            let fraction = (bytes as f64 / total.max(1) as f64).clamp(0., 1.) as f32;
            (
                t!(
                    "extensions.download_meter",
                    done = format_size(bytes),
                    total = format_size(total),
                    percent = (fraction * 100.) as u8,
                    speed = format_size(rate)
                ),
                NotificationProgress::Fraction(fraction),
                false,
            )
        }
        Stage::Finished { success: true, .. } => (
            t!("extensions.install_complete"),
            NotificationProgress::None,
            false,
        ),
        Stage::Finished { success: false, .. } => (
            t!("extensions.install_failed"),
            NotificationProgress::None,
            true,
        ),
    };
    crate::explorer::extension_install_toast(id, format!("{title} · {label}"), progress, failure)
}

#[cfg(test)]
pub(crate) fn report_archive_progress_for_test(owner: WindowId, cx: &mut App) {
    let install = begin("archive-tools", "extensions.archive_title", cx);
    cx.global_mut::<Notices>()
        .0
        .get_mut("archive-tools")
        .expect("archive notice")
        .0 = Some(owner);
    let mut progress = install.download(50_000_000);
    progress(25_000_000);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_counts_resumed_bytes_towards_progress_without_counting_them_as_speed() {
        let install = Install(Arc::new(Mutex::new(Stage::Starting)));
        let mut report = install.download(2_000_000);
        report(1_900_000);
        assert!(matches!(
            *install.0.lock(),
            Stage::Downloading {
                bytes: 1_900_000,
                total: 2_000_000,
                rate: 0
            }
        ));
        report(2_000_000);
        assert!(matches!(
            *install.0.lock(),
            Stage::Downloading { bytes: 2_000_000, total: 2_000_000, rate } if rate > 0
        ));
        install.installing();
        assert!(matches!(*install.0.lock(), Stage::Installing));
        install.finish(true);
        assert!(matches!(
            *install.0.lock(),
            Stage::Finished { success: true, .. }
        ));
    }
}
