//! Settings › Search: the whole-PC search, its index, ranking, which drives and folders it
//! covers, and network locations.

use std::borrow::Cow;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{AnyElement, App, ClickEvent, Context, SharedString, div, prelude::*};
use rust_i18n::t;

use super::rows::{
    Ui, card, card_min_h, choice, group, group_with, needs, nested, nested_row, row, row_desc,
    row_icon, row_text, set, switch, text_button,
};
use super::{Page, SettingsPanel};
use crate::assets::Icon;
use crate::settings::{IndexDay, IndexIntervalUnit, IndexScheduleMode, IndexUpdates, Settings};
use crate::theme;

pub(super) fn draw(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> Vec<AnyElement> {
    search_page(p, cx)
}

/// "Rank by what you open": the switch, and a way to forget the history (only while there is
/// one, so pressing it visibly does something).
fn search_history_card(s: &Settings, cx: &mut App) -> AnyElement {
    let remembered = crate::search_history::SearchHistory::global(cx)
        .read(cx)
        .len();
    let clear = if remembered > 0 {
        text_button(
            "clear-search-history",
            t!("settings.search_history_clear"),
            |_: &ClickEvent, _, cx: &mut App| {
                let store = crate::search_history::SearchHistory::global(cx);
                store.update(cx, crate::search_history::SearchHistory::clear);
                // The settings page doesn't observe the history; redraw so the button goes away
                cx.refresh_windows();
            },
        )
    } else {
        div()
            .text_size(theme::fs_12())
            .text_color(theme::text_subtle())
            .child(t!("settings.search_history_none").to_string())
            .into_any_element()
    };
    card(
        Icon::History,
        t!("settings.search_history"),
        Some(t!("settings.search_history_desc")),
        div()
            .flex()
            .items_center()
            .gap(theme::s_12())
            .child(clear)
            .child(switch("search-history", s.search_history, |st| {
                st.search_history = !st.search_history;
            }))
            .into_any_element(),
    )
}

/// "Live updates" button: installs or removes the background service (UAC prompt); shows text only while waiting.
/// Same action as the lightning button in the search scope bar, placed here so it is easier to find.
fn service_control(cx: &App) -> AnyElement {
    let (installed, outdated, busy) = crate::global_search::GlobalSearch::global(cx)
        .map_or_default(|g| {
            let g = g.read(cx);
            (
                g.service_installed == Some(true),
                g.service_outdated.is_some(),
                g.service_busy,
            )
        });
    if busy {
        return div()
            .text_size(theme::fs_12())
            .text_color(theme::text_muted())
            .child(t!("search.service_busy").to_string())
            .into_any_element();
    }
    let toggle = text_button(
        "search-service",
        if installed {
            t!("settings.service_remove")
        } else {
            t!("settings.service_install")
        },
        move |_: &ClickEvent, _, cx: &mut App| {
            if let Some(global) = crate::global_search::GlobalSearch::global(cx) {
                global.update(cx, |g, cx| g.set_service(!installed, cx));
                cx.refresh_windows();
            }
        },
    );
    if !(installed && outdated) {
        return toggle;
    }
    // Installing again copies this Iris's program over the service's and keeps its settings.
    let update = text_button(
        "search-service-update",
        t!("settings.service_update"),
        |_: &ClickEvent, _, cx: &mut App| {
            if let Some(global) = crate::global_search::GlobalSearch::global(cx) {
                global.update(cx, |g, cx| g.set_service(true, cx));
                cx.refresh_windows();
            }
        },
    );
    div()
        .flex()
        .gap(theme::s_8())
        .child(update)
        .child(toggle)
        .into_any_element()
}

/// The service row's description: what it does, or that it's from another version of Iris.
fn service_desc(cx: &App) -> Cow<'static, str> {
    let outdated = crate::global_search::GlobalSearch::global(cx).and_then(|g| {
        let g = g.read(cx);
        (g.service_installed == Some(true))
            .then(|| g.service_outdated.clone())
            .flatten()
    });
    if outdated.is_some() {
        t!("settings.service_outdated")
    } else {
        t!("settings.service_desc")
    }
}

/// Above this many indexed items, suggest adding only frequently used subfolders.
const LARGE_NETWORK_INDEX: usize = 1_000_000;

pub(super) struct DeleteIndexesAsk {
    focus: gpui::FocusHandle,
    revision: u64,
}

impl SettingsPanel {
    pub(super) fn close_delete_indexes(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let focus = self.focus.clone();
        crate::components::DialogSlot::dismiss(
            self,
            |this| &mut this.delete_indexes,
            Some((&focus, window)),
            cx,
        );
    }

    pub(super) fn delete_indexes_dialog(&self, cx: &Context<Self>) -> Option<AnyElement> {
        use crate::components::{Button, Dialog, DialogButtons};
        self.delete_indexes
            .render(|ask, _| {
                let panel = cx.weak_entity();
                let revision = ask.revision;
                let cancel =
                    Button::new("delete-indexes-cancel", t!("confirm.cancel").into_owned())
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.close_delete_indexes(window, cx);
                        }));
                let confirm = Button::new(
                    "delete-indexes-confirm",
                    t!("settings.delete_indexes").into_owned(),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    if this
                        .delete_indexes
                        .as_ref()
                        .is_none_or(|ask| ask.revision != revision)
                    {
                        return;
                    }
                    this.close_delete_indexes(window, cx);
                    if let Some(global) = crate::global_search::GlobalSearch::global(cx) {
                        global.update(cx, |g, cx| g.delete_indexes(revision, cx));
                    }
                }));
                Some(
                    Dialog::new(
                        "delete-indexes-dialog",
                        t!("settings.delete_indexes_title").into_owned(),
                    )
                    .debug_selector(|| "delete-indexes-dialog".to_owned())
                    .message(t!("settings.delete_indexes_desc").into_owned())
                    .focus_scope(&ask.focus)
                    .on_cancel(move |window, cx| {
                        let _ = panel.update(cx, |this, cx| this.close_delete_indexes(window, cx));
                    })
                    .on_dismiss(cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                        this.close_delete_indexes(window, cx);
                    }))
                    .buttons(DialogButtons::new(cancel, confirm).danger(true)),
                )
            })
            .map(IntoElement::into_any_element)
    }
}

fn search_service_options(on: bool, cx: &Context<SettingsPanel>) -> AnyElement {
    use crate::global_search::{GlobalSearch, PurgeStatus};
    let global = GlobalSearch::global(cx);
    let status = global
        .as_ref()
        .map_or(PurgeStatus::Idle, |g| g.read(cx).purge_status);
    let toggle = if status == PurgeStatus::Running {
        crate::components::Switch::new("global-search", on)
            .disabled(true)
            .into_any_element()
    } else {
        switch("global-search", on, |st| {
            st.global_search = !st.global_search;
        })
    };
    let mut controls = div().flex().items_center().gap(theme::s_8());
    if !on {
        let revision = global.as_ref().map_or(0, |g| g.read(cx).revision);
        let control = match status {
            PurgeStatus::Running => div()
                .child(t!("settings.deleting_indexes").into_owned())
                .into_any_element(),
            PurgeStatus::Done => div()
                .child(t!("settings.deleted_indexes").into_owned())
                .into_any_element(),
            PurgeStatus::Idle | PurgeStatus::Failed => text_button(
                "delete-search-indexes",
                t!("settings.delete_indexes"),
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    this.delete_indexes
                        .show(DeleteIndexesAsk { focus, revision });
                    cx.notify();
                }),
            ),
        };
        controls = controls.child(control);
    }
    let description = if status == PurgeStatus::Failed {
        t!("settings.delete_indexes_failed")
    } else {
        t!("settings.search_service_desc")
    };
    group(
        None,
        vec![card(
            Icon::Search,
            t!("settings.search_service_enabled"),
            Some(description),
            controls.child(toggle).into_any_element(),
        )],
    )
}

/// Settings › Search. Configure spelling before enabling the whole-PC index.
fn search_page(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> Vec<AnyElement> {
    let s = p.s;
    let ui = p.ui;
    let on = s.global_search;
    let main = search_service_options(on, cx);
    let phonetics = phonetic_options(s, ui);
    let index = group(
        Some(t!("settings.search_index")),
        vec![
            card(
                Icon::Subfolders,
                t!("settings.skip_build_dirs"),
                Some(t!("settings.skip_build_dirs_desc")),
                switch("search-skip-build", s.search_skip_build_dirs, |st| {
                    st.search_skip_build_dirs = !st.search_skip_build_dirs;
                }),
            ),
            needs(
                !crate::paths::is_portable(),
                card(
                    Icon::Bolt,
                    t!("settings.service"),
                    Some(service_desc(cx)),
                    service_control(cx),
                ),
            ),
        ],
    );
    let ranking = group(
        Some(t!("settings.search_ranking")),
        vec![search_history_card(s, cx)],
    );
    let scope = group_with(
        Some(t!("settings.search_scope")),
        Some(t!("settings.search_scope_desc")),
        search_scope_rows(s, crate::platform::sys::fixed_drive_roots()),
    );
    let network = group_with(
        Some(t!("settings.search_network")),
        Some(t!("settings.search_network_desc")),
        network_search_rows(s, cx),
    );
    let dependent = |key, content| {
        super::SearchSection {
            key,
            on,
            collapse: false,
            content,
        }
        .into_any_element()
    };
    let mut out = vec![
        main,
        dependent("search-section-0", index),
        phonetics,
        dependent("search-section-1", index_updates(p, cx)),
        dependent("search-section-2", drive_settings(p, cx)),
        dependent("search-section-3", frequent_folders(s, cx)),
        dependent("search-section-4", excluded_folders(s)),
    ];
    out.extend([
        ranking,
        dependent("search-section-5", scope),
        dependent("search-section-6", network),
    ]);
    out
}

fn phonetic_options(s: &Settings, ui: &Ui) -> AnyElement {
    let phonetics = vec![
        nested(
            card(
                Icon::Globe,
                t!("settings.search_pinyin"),
                Some(t!("settings.search_pinyin_desc")),
                switch("search-pinyin", s.pinyin_matching, |st| {
                    st.pinyin_matching = !st.pinyin_matching;
                }),
            ),
            if s.pinyin_matching {
                vec![spelling_row(s, ui)]
            } else {
                super::search::forget(&t!("settings.search_spelling"));
                Vec::new()
            },
        ),
        card(
            Icon::Globe,
            t!("settings.search_japanese"),
            Some(t!("settings.search_japanese_desc")),
            switch("search-japanese", s.japanese_matching, |st| {
                st.japanese_matching = !st.japanese_matching;
            }),
        ),
        card(
            Icon::Globe,
            t!("settings.search_korean"),
            Some(t!("settings.search_korean_desc")),
            switch("search-korean", s.korean_matching, |st| {
                st.korean_matching = !st.korean_matching;
            }),
        ),
    ];
    group(Some(t!("settings.search_phonetics")), phonetics)
}

fn day_label(day: IndexDay) -> Cow<'static, str> {
    match day {
        IndexDay::Daily => t!("settings.index_daily"),
        IndexDay::Sunday => t!("settings.index_sunday"),
        IndexDay::Monday => t!("settings.index_monday"),
        IndexDay::Tuesday => t!("settings.index_tuesday"),
        IndexDay::Wednesday => t!("settings.index_wednesday"),
        IndexDay::Thursday => t!("settings.index_thursday"),
        IndexDay::Friday => t!("settings.index_friday"),
        IndexDay::Saturday => t!("settings.index_saturday"),
    }
}

impl IndexUpdates {
    pub(in crate::workspace) fn choices() -> [(IndexScheduleMode, Cow<'static, str>); 4] {
        [
            (IndexScheduleMode::Automatic, t!("settings.index_automatic")),
            (IndexScheduleMode::Calendar, t!("settings.index_calendar")),
            (IndexScheduleMode::Interval, t!("settings.index_scheduled")),
            (IndexScheduleMode::Never, t!("settings.index_never")),
        ]
    }

    pub(in crate::workspace) fn description(self) -> Cow<'static, str> {
        match self.schedule {
            IndexScheduleMode::Automatic => t!("settings.index_automatic_desc"),
            IndexScheduleMode::Never if self.realtime => t!("settings.index_monitor_only"),
            IndexScheduleMode::Never => t!("settings.index_manual_desc"),
            _ => t!("settings.index_policy_desc"),
        }
    }
}

fn index_summary(options: IndexUpdates) -> Cow<'static, str> {
    let scheduled = match options.schedule {
        IndexScheduleMode::Automatic => t!("settings.index_automatic"),
        IndexScheduleMode::Calendar => t!(
            "settings.index_calendar_summary",
            day = day_label(options.day),
            time = format!("{:02}:00", options.hour)
        ),
        IndexScheduleMode::Interval => match options.unit {
            IndexIntervalUnit::Minutes => t!(
                "settings.index_minutes",
                minutes = options.normalized_interval()
            ),
            IndexIntervalUnit::Hours => t!(
                "settings.index_hours",
                hours = options.normalized_interval()
            ),
        },
        IndexScheduleMode::Never => {
            return if options.realtime {
                t!("settings.index_monitor_only")
            } else {
                t!("settings.index_manual")
            };
        }
    };
    if options.realtime {
        t!("settings.index_monitor_with_schedule", schedule = scheduled)
    } else {
        scheduled
    }
}

fn schedule_details(p: &Page<'_>, cx: &App) -> Vec<AnyElement> {
    let options = p.s.search_index_updates;
    match options.schedule {
        IndexScheduleMode::Calendar => {
            use IndexDay::{Daily, Friday, Monday, Saturday, Sunday, Thursday, Tuesday, Wednesday};
            let days = [
                Daily, Sunday, Monday, Tuesday, Wednesday, Thursday, Friday, Saturday,
            ]
            .map(|day| (day, day_label(day)));
            let hours: Vec<_> = (0..24)
                .map(|hour| (hour, Cow::Owned(format!("{hour:02}:00"))))
                .collect();
            vec![
                nested_row(
                    Icon::Calendar,
                    t!("settings.index_day"),
                    None,
                    choice(
                        "index-schedule-day",
                        &days,
                        options.day,
                        |s, day| s.search_index_updates.day = day,
                        p.ui,
                    ),
                ),
                nested_row(
                    Icon::Clock,
                    t!("settings.index_hour"),
                    None,
                    choice(
                        "index-schedule-hour",
                        &hours,
                        options.hour,
                        |s, hour| s.search_index_updates.hour = hour,
                        p.ui,
                    ),
                ),
            ]
        }
        IndexScheduleMode::Interval => {
            use gpui::Focusable as _;
            let input = &p.panel.index_interval_input;
            let focused = input.focus_handle(cx).is_focused(p.window);
            let (min, max) = options.unit.bounds();
            let desc = if focused && !valid_index_interval(input.read(cx).text(), options) {
                t!("settings.index_interval_invalid", min = min, max = max)
            } else {
                t!("settings.index_interval_bounds", min = min, max = max)
            };
            vec![
                nested_row(
                    Icon::Clock,
                    t!("settings.index_interval_unit"),
                    None,
                    choice(
                        "index-interval-unit",
                        &[
                            (
                                IndexIntervalUnit::Minutes,
                                t!("settings.index_unit_minutes"),
                            ),
                            (IndexIntervalUnit::Hours, t!("settings.index_unit_hours")),
                        ],
                        options.unit,
                        |s, unit| {
                            let options = &mut s.search_index_updates;
                            options.unit = unit;
                            options.interval = options.normalized_interval();
                        },
                        p.ui,
                    ),
                ),
                nested_row(
                    Icon::Sliders,
                    t!("settings.index_interval"),
                    Some(desc),
                    crate::components::field_frame(focused)
                        .w(theme::scaled_px(72.))
                        .child(input.clone())
                        .into_any_element(),
                ),
            ]
        }
        IndexScheduleMode::Never | IndexScheduleMode::Automatic => Vec::new(),
    }
}

fn valid_index_interval(text: &str, options: IndexUpdates) -> bool {
    let (min, max) = options.unit.bounds();
    text.trim()
        .parse::<u32>()
        .is_ok_and(|value| (min..=max).contains(&value))
}

impl SettingsPanel {
    pub(super) fn on_index_interval_input(
        &mut self,
        _: &gpui::Entity<crate::text_input::TextInput>,
        event: &crate::text_input::InputEvent,
        _: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        use crate::text_input::InputEvent;
        match event {
            InputEvent::Changed => cx.notify(),
            InputEvent::Confirm => self.commit_index_interval(false, cx),
            InputEvent::Cancel => self.sync_index_interval(cx),
        }
    }

    pub(super) fn commit_index_interval(&self, leaving: bool, cx: &mut Context<Self>) {
        let options = crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .search_index_updates;
        let text = self.index_interval_input.read(cx).committed_text();
        let text = text.trim();
        if options.schedule == IndexScheduleMode::Interval && valid_index_interval(text, options) {
            if let Ok(value) = text.parse::<u32>()
                && value != options.interval
            {
                set(cx, |s| s.search_index_updates.interval = value);
            }
            self.sync_index_interval(cx);
        } else if leaving {
            self.sync_index_interval(cx);
        }
        cx.notify();
    }

    pub(super) fn sync_index_interval(&self, cx: &mut App) {
        let interval = crate::settings::SettingsStore::global(cx)
            .read(cx)
            .settings
            .search_index_updates
            .normalized_interval();
        let text = interval.to_string();
        if self.index_interval_input.read(cx).text() != text {
            self.index_interval_input
                .update(cx, |input, cx| input.set_text(text, cx));
        }
    }
}

fn index_updates(p: &Page<'_>, cx: &App) -> AnyElement {
    let options = p.s.search_index_updates;
    let monitor = card(
        Icon::Bolt,
        t!("settings.index_monitor"),
        Some(t!("settings.index_monitor_desc")),
        switch("index-monitor", options.realtime, |s| {
            s.search_index_updates.realtime = !s.search_index_updates.realtime;
        }),
    );
    let mut schedule_children = schedule_details(p, cx);
    if matches!(
        options.schedule,
        IndexScheduleMode::Never | IndexScheduleMode::Automatic
    ) {
        super::search::forget(&t!("settings.index_catch_up"));
    } else {
        schedule_children.push(nested_row(
            Icon::Refresh,
            t!("settings.index_catch_up"),
            Some(t!("settings.index_catch_up_desc")),
            switch("index-catch-up", options.catch_up, |s| {
                s.search_index_updates.catch_up = !s.search_index_updates.catch_up;
            }),
        ));
    }
    let schedule = nested(
        card(
            Icon::Calendar,
            t!("settings.index_policy"),
            Some(options.description()),
            choice(
                "index-update-policy",
                &IndexUpdates::choices(),
                options.schedule,
                |s, value| s.search_index_updates.schedule = value,
                p.ui,
            ),
        ),
        schedule_children,
    );
    group(
        Some(t!("settings.index_policy_group")),
        vec![monitor, schedule, index_state_row(options, cx)],
    )
}

fn drive_settings(p: &Page<'_>, cx: &App) -> AnyElement {
    use crate::settings::IndexSpeed;
    let v = &p.s.volume_index;
    let mut rows = vec![
        card(
            Icon::Bolt,
            t!("settings.index_speed"),
            Some(t!("settings.index_hint")),
            choice(
                "volume-speed",
                &[
                    (IndexSpeed::Auto, t!("settings.index_auto")),
                    (IndexSpeed::Quiet, t!("settings.index_quiet")),
                    (IndexSpeed::Fast, t!("settings.index_fast")),
                ],
                v.speed,
                |s, speed| s.volume_index.speed = speed,
                p.ui,
            ),
        ),
        card(
            Icon::Drive,
            t!("settings.index_external"),
            None,
            switch("volume-external", v.external, |s| {
                s.volume_index.external = !s.volume_index.external;
            }),
        ),
        card(
            Icon::Drive,
            t!("settings.index_removable"),
            None,
            switch("volume-removable", v.removable, |s| {
                s.volume_index.removable = !s.volume_index.removable;
            }),
        ),
        card(
            Icon::Calendar,
            t!("settings.index_keep"),
            None,
            choice(
                "volume-days",
                &[
                    (0, t!("onboarding.off")),
                    (7, t!("settings.index_days", n = 7)),
                    (30, t!("settings.index_days", n = 30)),
                    (90, t!("settings.index_days", n = 90)),
                ],
                v.keep_days,
                |s, days| s.volume_index.keep_days = days,
                p.ui,
            ),
        ),
    ];
    if v.keep_days > 0 {
        rows.push(card(
            Icon::Drive,
            t!("settings.index_show_offline"),
            None,
            switch("volume-show-offline", v.show_offline, |st| {
                st.volume_index.show_offline = !st.volume_index.show_offline;
            }),
        ));
    }
    volume_rows(&mut rows, cx);
    for (i, id) in v.excluded.iter().enumerate() {
        let target = id.clone();
        rows.push(network_row(
            ("volume-restore", i),
            Icon::Drive,
            std::path::Path::new(id),
            None,
            true,
            t!("settings.search_network_readd").into_owned(),
            move |st| st.volume_index.excluded.retain(|s| s != &target),
        ));
    }
    group(Some(t!("settings.index_drives")), rows)
}

fn volume_rows(rows: &mut Vec<AnyElement>, cx: &App) {
    if let Some(g) = crate::global_search::GlobalSearch::global(cx) {
        let global = g.read(cx);
        for (i, slot) in global.slots().iter().enumerate() {
            if slot.id.is_empty() {
                continue;
            }
            let service = std::sync::Arc::downgrade(&slot.service);
            let status = slot.service.status();
            let detail = status
                .scanning
                .map(|count| t!("settings.index_scanning", count = count))
                .or_else(|| status.count.map(|n| t!("settings.index_items", n = n)));
            let unavailable = slot.service.unavailable_folders();
            let detail = if unavailable > 0 && !status.busy {
                Some(t!(
                    "settings.index_incomplete_dirs",
                    n = status.count.unwrap_or_default(),
                    unavailable = unavailable
                ))
            } else {
                detail
            };
            let id = slot.id.clone();
            let target = id.clone();
            let controls = div()
                .flex()
                .gap(theme::s_4())
                .child(
                    crate::components::Button::new(
                        ("volume-rebuild", i),
                        t!("settings.index_update_now").into_owned(),
                    )
                    .in_row()
                    .key_stop()
                    .disabled(status.busy)
                    .on_click(move |_, _, _| {
                        if let Some(s) = service.upgrade() {
                            s.rebuild();
                        }
                    }),
                )
                .child(volume_pause(i, id, false))
                .child(
                    crate::components::Button::new(
                        ("volume-exclude", i),
                        t!("launcher.exclude").into_owned(),
                    )
                    .in_row()
                    .key_stop()
                    .on_click(move |_, _, cx| {
                        set(cx, |st| st.volume_index.excluded.push(target.clone()));
                    }),
                );
            rows.push(card(
                Icon::Drive,
                slot.root.display().to_string(),
                detail,
                controls.into_any_element(),
            ));
        }
        for (i, id) in global.paused.iter().enumerate() {
            rows.push(card(
                Icon::Drive,
                id.clone(),
                None,
                volume_pause(i, id.clone(), true),
            ));
        }
        for (i, entry) in global.offline().iter().enumerate() {
            let id = entry.id.clone();
            rows.push(card(
                Icon::Drive,
                id.clone(),
                Some(t!(
                    "settings.index_offline",
                    n = entry.days,
                    mb = entry.bytes.div_ceil(1024 * 1024)
                )),
                crate::components::Button::new(
                    ("volume-clear", i),
                    t!("settings.index_clear_cache").into_owned(),
                )
                .in_row()
                .key_stop()
                .on_click(move |_, _, cx| {
                    if let Some(g) = crate::global_search::GlobalSearch::global(cx) {
                        g.update(cx, |g, cx| g.clear_offline(&id, cx));
                    }
                })
                .into_any_element(),
            ));
        }
    }
}

fn volume_pause(i: usize, id: String, paused: bool) -> AnyElement {
    let title = if paused {
        t!("settings.index_resume")
    } else {
        t!("settings.index_pause")
    };
    crate::components::Button::new(
        (
            if paused {
                "volume-resume"
            } else {
                "volume-pause"
            },
            i,
        ),
        title.into_owned(),
    )
    .in_row()
    .key_stop()
    .on_click(move |_, _, cx| {
        if let Some(g) = crate::global_search::GlobalSearch::global(cx) {
            g.update(cx, |g, cx| g.pause_volume(&id, cx));
        }
    })
    .into_any_element()
}

fn index_state_row(options: IndexUpdates, cx: &App) -> AnyElement {
    use crate::global_search::GlobalSearch;
    let global = GlobalSearch::global(cx);
    let busy = global
        .as_ref()
        .is_some_and(|g| g.read(cx).index_update_busy());
    let description = global.as_ref().map_or_else(
        || t!("settings.index_no_snapshot"),
        |g| {
            let g = g.read(cx);
            let last = g
                .index_status_label()
                .map(|(count, time)| t!("settings.index_snapshot", count = count, time = time));
            let progress = if let Some(scanned) = g.status.scanning {
                Some(t!("settings.index_scanning", count = scanned))
            } else if g.status.waiting {
                Some(t!("settings.index_waiting"))
            } else {
                busy.then(|| t!("settings.index_preparing"))
            };
            match (progress, last) {
                (Some(status), Some(previous)) => t!(
                    "settings.index_state_with_previous",
                    status = status,
                    previous = previous
                ),
                (Some(text), None) | (None, Some(text)) => text,
                (None, None) => t!("settings.index_no_snapshot"),
            }
        },
    );
    card(
        Icon::Drive,
        t!("settings.index_state"),
        Some(t!(
            "settings.index_state_detail",
            policy = index_summary(options),
            status = description
        )),
        crate::components::Button::new(
            "index-update-now",
            t!("settings.index_update_now").into_owned(),
        )
        .in_row()
        .disabled(busy)
        .key_stop()
        .on_click(|_, _, cx| GlobalSearch::rebuild_now(cx))
        .into_any_element(),
    )
}

fn frequent_folders(s: &Settings, cx: &App) -> AnyElement {
    let folders = crate::global_search::GlobalSearch::global(cx)
        .map_or_else(Vec::new, |g| g.read(cx).frequent_folders());
    let rows = folders
        .into_iter()
        .filter(|(path, _)| {
            !s.search_excluded
                .iter()
                .chain(&s.search_skipped_drives)
                .any(|scope| iris_core::path::is_within(path, scope))
        })
        .map(|(path, count)| {
            let target = path.clone();
            let button = crate::components::Button::new(
                "exclude-frequent-folder",
                t!("settings.exclude_folder_action").into_owned(),
            )
            .selector(format!("exclude-frequent-{}", path.display()))
            .in_row()
            .key_stop()
            .on_click(move |_, _, cx| set(cx, |st| st.exclude_index_folder(target.clone())))
            .into_any_element();
            super::rows::indexed_folder(
                &path,
                t!("settings.folder_change_count", count = count),
                button,
            )
        })
        .collect::<Vec<_>>();
    let description = if rows.is_empty() {
        t!("settings.frequent_folders_empty")
    } else {
        t!("settings.frequent_folders_desc")
    };
    let header = super::rows::wrapping_card(
        "frequent-index-folders",
        Icon::History,
        t!("settings.frequent_folders"),
        Some(description),
        div().into_any_element(),
    );
    group(None, vec![nested(header, rows)])
}

fn excluded_folders(s: &Settings) -> AnyElement {
    let empty = s.search_excluded.is_empty();
    let add = text_button(
        "index-exclude-add",
        t!("settings.index_add_folder"),
        |_, _, cx| {
            let result = cx.prompt_for_paths(gpui::PathPromptOptions {
                files: false,
                directories: true,
                multiple: true,
                prompt: None,
            });
            cx.spawn(async move |cx| {
                if let Ok(Ok(Some(paths))) = result.await {
                    cx.update(|cx| {
                        set(cx, |st| {
                            for path in paths {
                                st.exclude_index_folder(path);
                            }
                        });
                    });
                }
            })
            .detach();
        },
    );
    let header = super::rows::wrapping_card(
        "index-exclusions",
        Icon::EyeOff,
        t!("settings.index_exclusions"),
        Some(if empty {
            t!("settings.index_exclusions_empty")
        } else {
            t!("settings.index_exclusions_desc")
        }),
        div()
            .flex()
            .flex_wrap()
            .gap(theme::s_4())
            .child(add)
            .when(!empty, |d| {
                d.child(text_button(
                    "index-exclude-clear",
                    t!("settings.index_clear"),
                    |_, window, cx| {
                        let answer = window.prompt(
                            gpui::PromptLevel::Warning,
                            &t!("settings.index_clear_title"),
                            Some(&t!("settings.index_clear_detail")),
                            &[
                                gpui::PromptButton::ok(t!("settings.index_clear").into_owned()),
                                gpui::PromptButton::cancel(t!("confirm.cancel").into_owned()),
                            ],
                            cx,
                        );
                        cx.spawn(async move |cx| {
                            if answer.await == Ok(0) {
                                cx.update(|cx| set(cx, Settings::clear_index_exclusions));
                            }
                        })
                        .detach();
                    },
                ))
            })
            .into_any_element(),
    );
    let mut folders = Vec::new();
    for (index, path) in s.search_excluded.iter().enumerate() {
        let target = path.clone();
        let restore = crate::components::Button::new(
            ("index-exclude-remove", index),
            t!("settings.index_remove_folder").into_owned(),
        )
        .in_row()
        .key_stop()
        .into_div()
        .on_click(move |_: &ClickEvent, _, cx| set(cx, |st| st.restore_index_folder(&target)))
        .into_any_element();
        folders.push(super::rows::indexed_folder(
            path,
            t!("settings.index_excluded_manual"),
            restore,
        ));
    }
    group(None, vec![nested(header, folders)])
}

fn spelling_row(s: &Settings, ui: &Ui) -> AnyElement {
    use iris_core::SearchSpelling;
    nested_row(
        Icon::Font,
        t!("settings.search_spelling"),
        Some(t!("settings.search_spelling_desc")),
        choice(
            "search-spelling",
            &[
                (SearchSpelling::Pinyin, t!("settings.search_full_pinyin")),
                (SearchSpelling::Xiaohe, t!("launcher.flypy")),
                (SearchSpelling::Ziranma, t!("launcher.natural")),
                (SearchSpelling::Microsoft, t!("launcher.microsoft")),
                (SearchSpelling::Abc, t!("launcher.abc")),
                (SearchSpelling::Jiajia, t!("launcher.pyjj")),
            ],
            s.search_spelling,
            |st, spelling| st.search_spelling = spelling,
            ui,
        ),
    )
}

/// Network locations: auto-add, then each searched or excluded location with its status.
/// Locations are added from the sidebar network context menu.
fn network_search_rows(s: &crate::settings::Settings, cx: &App) -> Vec<AnyElement> {
    let global = crate::global_search::GlobalSearch::global(cx);
    let drives = crate::platform::sys::network_drive_roots();
    let searched = s.searched_network(&drives, crate::global_search::network_target);
    let state_of = |root: &PathBuf| -> Option<String> {
        let g = global.as_ref()?.read(cx);
        let n = g.net.iter().find(|n| n.root == *root)?;
        let count = n
            .status
            .count
            .map(|c| tn!("search.index_network_items", c).into_owned());
        Some(match (n.awake, count) {
            (false, Some(count)) => {
                format!(
                    "{count}{}{}",
                    t!("ops.separator"),
                    t!("search.index_network_dormant")
                )
            }
            (false, None) => t!("search.index_network_waiting").into_owned(),
            (true, None) => t!("search.index_network_building").into_owned(),
            (true, Some(count)) if n.offline => {
                format!("{count}{}", t!("search.index_network_unreachable"))
            }
            (true, Some(count)) => count,
        })
        .map(|text| {
            // Very large share: suggest excluding it and adding only common subfolders.
            if n.status.count.is_some_and(|c| c >= LARGE_NETWORK_INDEX) {
                format!(
                    "{text}{}{}",
                    t!("ops.separator"),
                    t!("search.index_network_large")
                )
            } else {
                text
            }
        })
    };
    let mut rows: Vec<AnyElement> = vec![card(
        Icon::NetDrive,
        t!("settings.search_network_auto"),
        None,
        switch("search-net-auto", s.search_network_auto, |st| {
            st.search_network_auto = !st.search_network_auto;
        }),
    )];
    for (ix, root) in searched.iter().enumerate() {
        let target = root.clone();
        rows.push(network_row(
            ("search-net-remove", ix),
            Icon::NetDrive,
            root,
            state_of(root),
            false,
            t!("settings.search_network_skip").into_owned(),
            move |st| {
                st.search_network.retain(|p| *p != target);
                // Auto-added locations go on the exclusion list, otherwise they come back next time.
                if st.search_network_auto && !st.search_network_excluded.contains(&target) {
                    st.search_network_excluded.push(target.clone());
                }
            },
        ));
    }
    for (ix, root) in s.search_network_excluded.iter().enumerate() {
        let target = root.clone();
        rows.push(network_row(
            ("search-net-readd", ix),
            Icon::NetDrive,
            root,
            Some(t!("settings.search_network_excluded").into_owned()),
            true,
            t!("settings.search_network_readd").into_owned(),
            move |st| {
                st.search_network_excluded.retain(|p| *p != target);
                if !st.search_network_auto && !st.search_network.contains(&target) {
                    st.search_network.push(target.clone());
                }
            },
        ));
    }
    if rows.len() == 1 {
        rows.push(row(
            Icon::NetDrive,
            SharedString::from(t!("settings.search_network_empty").into_owned()),
            None,
            div().into_any_element(),
        ));
    }
    rows
}

/// Element ids (must be `'static`), one per drive letter.
macro_rules! drive_ids {
    ($prefix:literal) => {
        [
            concat!($prefix, "A"),
            concat!($prefix, "B"),
            concat!($prefix, "C"),
            concat!($prefix, "D"),
            concat!($prefix, "E"),
            concat!($prefix, "F"),
            concat!($prefix, "G"),
            concat!($prefix, "H"),
            concat!($prefix, "I"),
            concat!($prefix, "J"),
            concat!($prefix, "K"),
            concat!($prefix, "L"),
            concat!($prefix, "M"),
            concat!($prefix, "N"),
            concat!($prefix, "O"),
            concat!($prefix, "P"),
            concat!($prefix, "Q"),
            concat!($prefix, "R"),
            concat!($prefix, "S"),
            concat!($prefix, "T"),
            concat!($prefix, "U"),
            concat!($prefix, "V"),
            concat!($prefix, "W"),
            concat!($prefix, "X"),
            concat!($prefix, "Y"),
            concat!($prefix, "Z"),
        ]
    };
}

/// Search scope switches, one per drive letter.
const DRIVE_SWITCH_IDS: [&str; 26] = drive_ids!("search-drive-");

/// The `'static` id for `root`'s drive letter from `ids`.
fn drive_id(ids: &[&'static str; 26], root: &std::path::Path) -> Option<&'static str> {
    let letter = root.to_string_lossy().chars().next()?.to_ascii_uppercase();
    letter
        .is_ascii_uppercase()
        .then(|| ids[(letter as u8 - b'A') as usize])
}

/// Search scope: one switch per local disk.
fn search_scope_rows(s: &crate::settings::Settings, drives: Vec<PathBuf>) -> Vec<AnyElement> {
    let mut rows: Vec<AnyElement> = Vec::new();
    for root in drives {
        let Some(id) = drive_id(&DRIVE_SWITCH_IDS, &root) else {
            continue;
        };
        let on = !s
            .search_skipped_drives
            .iter()
            .any(|d| iris_core::path::same(d, &root));
        let target = root.clone();
        rows.push(row(
            Icon::Drive,
            SharedString::from(root.display().to_string()),
            None,
            switch(id, on, move |st| {
                let before = st.search_skipped_drives.len();
                st.search_skipped_drives
                    .retain(|d| !iris_core::path::same(d, &target));
                if st.search_skipped_drives.len() == before {
                    st.search_skipped_drives.push(target.clone());
                }
            }),
        ));
    }
    rows
}

/// Location row in the settings row format: icon, path and status, and an action button (stop
/// searching / restore).
fn network_row(
    id: (&'static str, usize),
    icon: Icon,
    root: &std::path::Path,
    state: Option<String>,
    dimmed: bool,
    action: String,
    apply: impl Fn(&mut Settings) + 'static,
) -> AnyElement {
    let apply = std::rc::Rc::new(apply);
    // Like every settings button: a Tab stop, named with its row for a screen reader.
    let button = crate::components::Button::new(id, action)
        .in_row()
        .key_stop()
        .into_div()
        .on_click(move |_: &ClickEvent, _, cx: &mut App| {
            let apply = Rc::clone(&apply);
            set(cx, move |st| apply(st));
        });
    div()
        .min_h(card_min_h())
        .px(theme::s_16())
        .py(theme::s_12())
        .flex()
        .items_center()
        .gap(theme::s_16())
        .child(row_icon(
            icon,
            if dimmed {
                theme::text_disabled()
            } else {
                theme::text_muted()
            },
        ))
        .child(
            row_text(
                SharedString::from(root.display().to_string()),
                state.map(|text| row_desc(Cow::Owned(text))),
            )
            .when(dimmed, |d| d.text_color(theme::text_muted())),
        )
        .child(div().flex_none().child(button))
        .into_any_element()
}
