//! Settings for the built-in launcher.

use super::rows::{choice, nested, nested_row};
use super::*;
use crate::settings::{LauncherExclusion, LauncherResults};

fn monitor(s: &Settings, ui: &Ui, cx: &App) -> AnyElement {
    let mut options = vec![(0, t!("launcher.current")), (1, t!("launcher.primary"))];
    let mut ids = Vec::new();
    let mut current = usize::from(s.launcher_results.primary_monitor);
    for (i, d) in cx.displays().into_iter().enumerate() {
        let Some((id, name)) = crate::launcher::display_identity(d.as_ref()) else {
            continue;
        };

        let b = d.bounds();
        let size = format!(
            "{:.0} × {:.0}",
            f32::from(b.size.width),
            f32::from(b.size.height)
        );
        let label = format!("{} {} · {name} {size}", t!("launcher.screen"), i + 1);
        let index = options.len();
        if s.launcher_display.as_ref() == Some(&id) {
            current = index;
        }
        options.push((index, label.into()));
        ids.push(id);
    }
    if let Some(id) = &s.launcher_display
        && !ids.contains(id)
    {
        current = options.len();
        options.push((current, t!("launcher.offline")));
        ids.push(id.clone());
    }
    choice(
        "launcher-monitor",
        &options,
        current,
        move |st, i| {
            st.launcher_results.primary_monitor = i == 1;
            st.launcher_display = i.checked_sub(2).and_then(|i| ids.get(i)).cloned();
        },
        ui,
    )
}
fn exclusions(s: &Settings) -> AnyElement {
    let system_files = card(
        Icon::EyeOff,
        t!("launcher.hide_system"),
        Some(t!("launcher.hide_system_hint")),
        switch(
            "launcher-hide-system",
            s.launcher_results.hide_system_files,
            |s| s.launcher_results.hide_system_files = !s.launcher_results.hide_system_files,
        ),
    );
    let add = card(
        Icon::Plus,
        t!("launcher.add_rule"),
        Some(t!("launcher.exclude_hint")),
        div()
            .flex()
            .gap(theme::s_4())
            .child(text_button(
                "launcher-exclude-file",
                t!("launcher.file"),
                |_, _, cx| crate::launcher::filters::pick_paths(false, cx),
            ))
            .child(text_button(
                "launcher-exclude-folder",
                t!("filter.type_folder"),
                |_, _, cx| crate::launcher::filters::pick_paths(true, cx),
            ))
            .child(text_button(
                "launcher-exclude-app",
                t!("launcher.app"),
                |_, _, cx| crate::launcher::pick_excluded_app(cx),
            ))
            .into_any_element(),
    );
    let children = s.launcher_excluded.iter().enumerate().map(|(i, rule)| {
        let (label, icon) = match rule {
            LauncherExclusion::File(p) => (p.display().to_string(), Icon::FileExt),
            LauncherExclusion::Folder(p) => (p.display().to_string(), Icon::Folder),
            LauncherExclusion::App { label, .. } => (label.clone(), Icon::WindowStart),
            LauncherExclusion::System { label, .. } => (label.clone(), Icon::Settings),
        };
        let rule = rule.clone();
        div()
            .id(("launcher-exclusion", i))
            .a11y(gpui::Role::ListItem, label.clone())
            .when(i > 0, |d| d.border_t_1().border_color(theme::line()))
            .child(card(
                icon,
                label,
                None,
                div()
                    .id(("launcher-rule", i))
                    .child(text_button(
                        "launcher-restore",
                        t!("launcher.restore"),
                        move |_, _, cx| set(cx, |s| s.launcher_excluded.retain(|r| r != &rule)),
                    ))
                    .into_any_element(),
            ))
    });
    let rules = div()
        .flex()
        .flex_col()
        .child(add)
        .when(!s.launcher_excluded.is_empty(), |d| {
            d.child(
                div()
                    .id("launcher-excluded-items")
                    .a11y(gpui::Role::List, t!("launcher.exclusions"))
                    .ml(theme::s_20())
                    .mr(theme::s_16())
                    .mb(theme::s_12())
                    .border_l_2()
                    .border_color(theme::line_strong())
                    .pl(theme::s_8())
                    .bg(theme::wash())
                    .children(children),
            )
        });
    group(
        Some(t!("launcher.exclusions")),
        vec![system_files, rules.into_any_element()],
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "settings cards in their displayed order"
)]
pub(super) fn draw(page: &Page<'_>, cx: &mut Context<SettingsPanel>) -> Vec<AnyElement> {
    let s = page.s;
    let ui = page.ui;
    let hotkey_label = if page.panel.shortcuts.recording_launcher() {
        t!("shortcuts.press").into_owned()
    } else {
        crate::commands::display(s.launcher_key())
    };
    vec![
        group(
            None,
            vec![
                card(
                    Icon::Search,
                    t!("launcher.enabled"),
                    Some(t!("launcher.enabled_desc")),
                    switch("launcher-enabled", s.launcher_enabled, |st| {
                        st.launcher_enabled = !st.launcher_enabled;
                    }),
                ),
                card(
                    Icon::Globe,
                    t!("launcher.english_input"),
                    Some(t!("launcher.english_input_hint")),
                    switch(
                        "launcher-english-input",
                        s.launcher_results.english_input,
                        |st| {
                            st.launcher_results.english_input = !st.launcher_results.english_input;
                        },
                    ),
                ),
                card(
                    Icon::Keyboard,
                    t!("launcher.shortcut"),
                    Some(if s.launcher_enabled && crate::launcher::hotkey_failed() {
                        t!("launcher.conflict")
                    } else {
                        t!("launcher.key_hint")
                    }),
                    div()
                        .flex()
                        .gap(theme::s_4())
                        .child(text_button(
                            "launcher-bind",
                            hotkey_label,
                            cx.listener(|this, _, _, cx| {
                                this.record_shortcut("launcher-hotkey", cx);
                            }),
                        ))
                        .child(text_button(
                            "launcher-default",
                            t!("shortcuts.reset"),
                            cx.listener(|this, _, _, cx| {
                                this.stop_recording(cx);
                                set(cx, |s| {
                                    s.launcher_hotkey = crate::settings::DEFAULT_LAUNCHER_HOTKEY;
                                    s.launcher_custom_key.clear();
                                });
                            }),
                        ))
                        .into_any_element(),
                ),
            ],
        ),
        group(
            Some(t!("launcher.sources")),
            vec![
                nested(
                    card(
                        Icon::FileExt,
                        t!("settings.files"),
                        Some(if s.global_search {
                            t!("launcher.file_hint")
                        } else {
                            t!("launcher.search_required")
                        }),
                        if s.global_search {
                            switch("launcher-files", s.launcher_results.files, |st| {
                                if st.global_search {
                                    st.launcher_results.files = !st.launcher_results.files;
                                }
                            })
                        } else {
                            crate::components::Switch::new("launcher-files", false)
                                .disabled(true)
                                .into_any_element()
                        },
                    ),
                    vec![nested_row(
                        Icon::Folder,
                        t!("launcher.index_scope"),
                        Some(t!("launcher.index_scope_hint")),
                        text_button(
                            "launcher-index-scope",
                            t!("launcher.open_index_settings"),
                            cx.listener(|this, _, _, cx| {
                                this.show_category(super::SEARCH, cx);
                            }),
                        ),
                    )],
                ),
                card(
                    Icon::WindowStart,
                    t!("launcher.app"),
                    None,
                    switch("launcher-apps", s.launcher_results.apps, |st| {
                        st.launcher_results.apps = !st.launcher_results.apps;
                    }),
                ),
                card(
                    Icon::Settings,
                    t!("launcher.settings"),
                    Some(t!("launcher.tools_hint")),
                    switch("launcher-system", s.launcher_results.settings, |st| {
                        st.launcher_results.settings = !st.launcher_results.settings;
                    }),
                ),
                card(
                    Icon::Power,
                    t!("launcher.actions"),
                    Some(t!("launcher.action_hint")),
                    switch("launcher-actions", s.launcher_results.actions, |st| {
                        st.launcher_results.actions = !st.launcher_results.actions;
                    }),
                ),
            ],
        ),
        group(
            None,
            vec![
                card(
                    Icon::ViewList,
                    t!("launcher.count"),
                    None,
                    choice(
                        "launcher-limit",
                        &(LauncherResults::MIN_VISIBLE_ROWS..=LauncherResults::MAX_VISIBLE_ROWS)
                            .map(|rows| (rows, rows.to_string().into()))
                            .collect::<Vec<_>>(),
                        s.launcher_results.visible_rows(),
                        |st, v| st.launcher_results.limit = v,
                        ui,
                    ),
                ),
                card(
                    Icon::Search,
                    t!("launcher.max_results"),
                    None,
                    choice(
                        "launcher-max-results",
                        &[
                            (0, t!("launcher.unlimited")),
                            (50, "50".into()),
                            (100, "100".into()),
                            (200, "200".into()),
                            (500, "500".into()),
                        ],
                        s.launcher_results.max_results,
                        |st, v| st.launcher_results.max_results = v,
                        ui,
                    ),
                ),
                card(
                    Icon::Density,
                    t!("launcher.scale"),
                    None,
                    choice(
                        "launcher-size",
                        &[
                            (0, t!("density.standard")),
                            (1, t!("launcher.large")),
                            (2, t!("launcher.larger")),
                        ],
                        s.launcher_results.launcher_size,
                        |st, v| st.launcher_results.launcher_size = v,
                        ui,
                    ),
                ),
                card(
                    Icon::Window,
                    t!("launcher.monitor"),
                    None,
                    monitor(s, ui, cx),
                ),
                card(
                    Icon::Dimensions,
                    t!("launcher.position"),
                    None,
                    choice(
                        "launcher-position",
                        &[
                            (0, t!("launcher.raised")),
                            (1, t!("launcher.top")),
                            (2, t!("launcher.left")),
                            (3, t!("launcher.right")),
                        ],
                        s.launcher_results.position,
                        |s, v| s.launcher_results.position = v,
                        ui,
                    ),
                ),
                card(
                    Icon::Clock,
                    t!("launcher.clock"),
                    None,
                    choice(
                        "launcher-clock",
                        &[
                            (0, t!("launcher.hide_clock")),
                            (1, "14:05".into()),
                            (2, "02:05 PM".into()),
                            (3, "2026-11-30 14:05".into()),
                            (4, "2026-11-30 02:05 PM".into()),
                            (5, "14:05:09".into()),
                            (6, "02:05:09 PM".into()),
                            (7, "2026-11-30 14:05:09".into()),
                            (8, "2026-11-30 02:05:09 PM".into()),
                        ],
                        s.launcher_results.clock_format,
                        |s, v| s.launcher_results.clock_format = v,
                        ui,
                    ),
                ),
                card(
                    Icon::Preview,
                    t!("launcher.preview"),
                    None,
                    switch("launcher-preview-on", s.launcher_results.preview, |s| {
                        s.launcher_results.preview = !s.launcher_results.preview;
                    }),
                ),
                nested(
                    card(
                        Icon::History,
                        t!("launcher.frequent"),
                        Some(t!("launcher.rank_hint")),
                        switch("launcher-frequent", s.launcher_results.frequent, |st| {
                            st.launcher_results.frequent = !st.launcher_results.frequent;
                        }),
                    ),
                    vec![nested_row(
                        Icon::Restore,
                        t!("launcher.clear"),
                        None,
                        text_button("launcher-clear", t!("launcher.clear"), |_, _, cx| {
                            crate::launcher::clear_history(cx);
                        }),
                    )],
                ),
            ],
        ),
        exclusions(s),
    ]
}
