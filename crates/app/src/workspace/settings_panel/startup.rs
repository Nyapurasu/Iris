//! Settings › Global: language, startup, Windows integration and settings backup.

use gpui::{AnyElement, App, Context, Focusable as _, div, prelude::*};
use rust_i18n::t;

use super::rows::{card, choice, expander, group, nested, nested_row, switch};
use super::{Page, SettingsPanel, backup, search};
use crate::a11y::A11yExt as _;
use crate::assets::Icon;
use crate::components::{Segmented, Switch, segment, segment_radius, uac_shield};
use crate::keynav::KeyStop as _;
use crate::settings::{Language, LastTabAction, NewTabAction, StartLocation};
use crate::shell::RecentFilesVisibility;
use crate::theme;

#[expect(
    clippy::too_many_lines,
    reason = "the page's cards, in the order shown"
)]
pub(super) fn draw(p: &Page<'_>, cx: &mut Context<SettingsPanel>) -> Vec<AnyElement> {
    let Page { s, ui, .. } = *p;
    let [
        start_menu,
        autostart,
        tray,
        location,
        restore_searches,
        resident,
        takeover,
        single_window,
    ] = [
        card(
            Icon::WindowStart,
            t!("settings.start_menu"),
            Some(t!("settings.start_menu_desc")),
            switch("start-menu", s.start_menu, |st| {
                st.start_menu = !st.start_menu;
                st.start_menu_offered = true;
            }),
        ),
        card(
            Icon::Bolt,
            t!("settings.autostart"),
            Some(t!("settings.autostart_desc")),
            switch("autostart", s.autostart, |st| {
                st.autostart = !st.autostart;
            }),
        ),
        card(
            Icon::Tray,
            t!("settings.tray"),
            None,
            switch("tray-icon", s.tray_icon, |st| {
                st.tray_icon = !st.tray_icon;
            }),
        ),
        card(
            Icon::KfHome,
            t!("settings.start"),
            None,
            choice(
                "start",
                &[
                    (StartLocation::HomePage, t!("home.title")),
                    (StartLocation::Home, t!("settings.start_home")),
                    (StartLocation::Folder, t!("settings.chosen_folder")),
                    (StartLocation::LastFolder, t!("settings.start_last")),
                    (StartLocation::LastSession, t!("settings.start_session")),
                ],
                s.start_location,
                |st, v| st.start_location = v,
                ui,
            ),
        ),
        card(
            Icon::Search,
            t!("settings.restore_searches"),
            None,
            switch("restore-searches", s.restore_searches, |st| {
                st.restore_searches = !st.restore_searches;
            }),
        ),
        card(
            Icon::Power,
            t!("settings.keep_running"),
            Some(t!("settings.keep_running_desc")),
            switch("keep-running", s.keep_running, |st| {
                st.keep_running = !st.keep_running;
            }),
        ),
        takeover_card(
            s.open_folders_in_iris,
            s.win_e_opens_iris,
            s.keep_running,
            cx,
        ),
        card(
            Icon::Window,
            t!("settings.single_window"),
            Some(t!("settings.single_window_desc")),
            switch("single-window", s.single_window, |st| {
                st.single_window = !st.single_window;
            }),
        ),
    ];
    let mut behavior = vec![location, restore_searches, resident];
    if s.start_location == StartLocation::Folder {
        let input = &p.panel.start_folder_input;
        behavior.push(card(
            Icon::KfHome,
            t!("settings.folder_to_open"),
            None,
            super::rows::command_field((input, input.focus_handle(cx).is_focused(p.window))),
        ));
    } else {
        search::forget(&t!("settings.folder_to_open"));
    }
    let mut integration = Vec::new();
    if crate::paths::is_portable() {
        for title in [
            t!("settings.start_menu"),
            t!("settings.autostart"),
            t!("settings.takeover"),
            t!("settings.win_e"),
        ] {
            search::forget(&title);
        }
        integration.push(
            div()
                .px(theme::s_16())
                .py(theme::s_8())
                .text_size(theme::fs_12())
                .text_color(theme::text_subtle())
                .child(t!("settings.portable").into_owned())
                .into_any_element(),
        );
    } else {
        behavior.push(takeover);
        if crate::update::installed_by_setup() {
            search::forget(&t!("settings.start_menu"));
        } else {
            integration.push(start_menu);
        }
        integration.push(autostart);
    }
    behavior.push(single_window);
    behavior.extend([
        card(
            Icon::TabOpen,
            t!("settings.one_tab_per_folder"),
            None,
            switch("one-tab-per-folder", s.one_tab_per_folder, |st| {
                st.one_tab_per_folder = !st.one_tab_per_folder;
            }),
        ),
        card(
            Icon::TabNew,
            t!("settings.new_tab"),
            None,
            choice(
                "new-tab",
                &[
                    (NewTabAction::GoToFolder, t!("settings.new_tab_box")),
                    (NewTabAction::Home, t!("settings.new_tab_home")),
                    (NewTabAction::Folder, t!("settings.chosen_folder")),
                    (NewTabAction::CurrentFolder, t!("settings.new_tab_here")),
                ],
                s.new_tab,
                |st, v| st.new_tab = v,
                ui,
            ),
        ),
        card(
            Icon::Close,
            t!("settings.last_tab"),
            None,
            choice(
                "last-tab",
                &[
                    (LastTabAction::CloseWindow, t!("settings.last_tab_close")),
                    (LastTabAction::Home, t!("settings.last_tab_home")),
                ],
                s.last_tab,
                |st, v| st.last_tab = v,
                ui,
            ),
        ),
    ]);
    if s.new_tab == NewTabAction::Folder {
        let input = &p.panel.new_tab_folder_input;
        behavior.push(card(
            Icon::KfHome,
            t!("settings.folder_to_open"),
            None,
            super::rows::command_field((input, input.focus_handle(cx).is_focused(p.window))),
        ));
    } else {
        search::forget(&t!("settings.folder_to_open"));
    }
    if cfg!(windows) {
        behavior.push(card(
            Icon::Lock,
            t!("bitlocker.setting"),
            Some(t!("bitlocker.setting_desc")),
            bitlocker_choice(s.bitlocker_in_iris == Some(true)),
        ));
    }
    integration.push(tray);
    integration.push(recent_files_card(p.panel, cx));
    let language = card(
        Icon::Globe,
        t!("settings.language"),
        None,
        choice(
            "language",
            &[
                (Language::System, t!("settings.language_system")),
                // Language names are written in their own language, so every locale uses the same strings.
                (Language::ZhTw, t!("settings.language_zh")),
                (Language::ZhCn, t!("settings.language_zh_cn")),
                (Language::En, t!("settings.language_en")),
                (Language::Ja, t!("settings.language_ja")),
                (Language::De, t!("settings.language_de")),
                (Language::Es, t!("settings.language_es")),
                (Language::Fr, t!("settings.language_fr")),
                (Language::PtBr, t!("settings.language_pt_br")),
                (Language::Ru, t!("settings.language_ru")),
                (Language::Ko, t!("settings.language_ko")),
            ],
            s.language,
            |st, v| st.language = v,
            ui,
        ),
    );
    let data = expander(
        "backup",
        Icon::Restore,
        t!("backup.title"),
        t!("backup.desc"),
        backup::backup_summary(),
        p.panel.expanded.contains("backup"),
        backup::backup_body(p.panel.backup.as_ref(), &p.panel.import_input, p.window, cx),
        ui,
        cx,
    );
    vec![
        group(None, vec![language]),
        group(Some(t!("settings.group_behavior")), behavior),
        group(Some(t!("settings.group_system_integration")), integration),
        group(None, vec![data]),
    ]
}

fn recent_files_card(panel: &SettingsPanel, cx: &App) -> AnyElement {
    let recent = &panel.recent_files;
    let state = recent.read(cx);
    let description = if state.visibility == Some(RecentFilesVisibility::Managed) {
        t!("settings.recent_files_managed")
    } else if state.change_failed {
        t!("settings.recent_files_failed")
    } else {
        t!("settings.recent_files_desc")
    };
    let enabled = state.visibility == Some(RecentFilesVisibility::Shown);
    let action = recent.clone();
    card(
        Icon::History,
        t!("home.recent"),
        Some(description),
        Switch::new("recent-files", enabled)
            .key_stop()
            .disabled(!state.can_change())
            .on_toggle(move |visible, _, cx| {
                action.update(cx, |recent, cx| recent.set_visible(visible, cx));
            })
            .into_any_element(),
    )
}

fn bitlocker_choice(enabled: bool) -> AnyElement {
    Segmented::new()
        .into_div()
        .id("bitlocker-in-iris")
        .a11y(gpui::Role::RadioGroup, t!("bitlocker.setting").into_owned())
        .children([true, false].into_iter().map(|on| {
            let selected = enabled == on;
            let label = if on {
                t!("onboarding.on")
            } else {
                t!("onboarding.off")
            }
            .into_owned();
            let id = if on {
                "bitlocker-in-iris-on"
            } else {
                "bitlocker-in-iris-off"
            };
            let option = div()
                .id(id)
                .debug_selector(move || id.into())
                .a11y(gpui::Role::RadioButton, label.clone())
                .aria_toggled(crate::a11y::toggled(selected))
                .key_stop()
                .h(theme::h_ctl_xs())
                .px(theme::s_8())
                .min_w(theme::scaled_px(48.))
                .flex()
                .items_center()
                .justify_center()
                .gap(theme::s_4())
                .text_size(theme::fs_12())
                .whitespace_nowrap()
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    super::rows::set(cx, |st| st.bitlocker_in_iris = Some(on));
                })
                .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.modifiers.modified() {
                        return;
                    }
                    match (on, event.keystroke.key.as_str()) {
                        (true, "right") => crate::keynav::next(window, cx),
                        (false, "left") => crate::keynav::prev(window, cx),
                        _ => return,
                    }
                    super::rows::set(cx, |st| st.bitlocker_in_iris = Some(!on));
                    cx.stop_propagation();
                });
            let option = if selected && on {
                option
                    .rounded(segment_radius())
                    .bg(theme::signal())
                    .text_color(theme::on_signal())
            } else {
                segment(option, selected, theme::text_muted())
            };
            option
                .when(on, |d| d.child(uac_shield(theme::icon_sm())))
                .child(label)
        }))
        .into_any_element()
}

/// "Open folders in Iris", with Win+E nested underneath (and, when administrator programs still
/// open File Explorer, the UAC "Fix" line, #451, #629).
fn takeover_card(on: bool, win_e: bool, resident: bool, cx: &App) -> AnyElement {
    let row = card(
        Icon::Explorer,
        t!("settings.takeover"),
        Some(t!("settings.takeover_desc")),
        super::rows::switch_usable("takeover", on, true, |st| {
            st.open_folders_in_iris = !st.open_folders_in_iris;
            if st.open_folders_in_iris {
                st.keep_running = true;
            }
        }),
    );
    let mut children = Vec::new();
    let status = crate::platform::takeover::admin_programs_status(cx);
    if status.shows_line(on && resident) {
        let fix = crate::components::Button::new(
            "takeover-admin-fix",
            t!("settings.takeover_admin_fix").to_string(),
        )
        .uac_shield()
        .in_row()
        .key_stop()
        .disabled(status.busy)
        .on_click(|_, _, cx| crate::platform::takeover::fix_admin_programs(cx))
        .into_any_element();
        children.push(nested_row(
            Icon::Lock,
            t!("settings.takeover_admin"),
            None,
            fix,
        ));
    }
    children.push(nested_row(
        Icon::Keyboard,
        t!("settings.win_e"),
        Some(t!("settings.win_e_desc")),
        super::rows::switch_usable("win-e", on && win_e, resident, move |st| {
            st.win_e_opens_iris = !(on && win_e);
            // Only means something while Iris opens folders.
            if st.win_e_opens_iris {
                st.open_folders_in_iris = true;
                st.keep_running = true;
            }
        }),
    ));
    nested(row, children)
}
