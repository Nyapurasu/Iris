//! Iris: a file explorer for Windows that never hangs.
//!
//! Usage:
//!   iris [path]
//!   iris --new-window [path]    a window of its own even when Settings › "Single window" is on
//!   iris <path> --bench startup|scroll|scroll-grid [--bench-out file]
//!   iris --bench index [--bench-out file]   build the search index headless, report time and
//!                                           memory (see `bench_index.rs`)
//!   iris [folder] --bench list [--bench-out file]   list and sort 100,000 items headless
//!                                           (see `bench_list.rs`)
//!   iris --no-resident [path]   don't use or become the resident process
//!   iris --quit                 quit the resident process
//!   iris --api <json>           an integration API request; prints the JSON reply (see `api.rs`
//!                               and `docs/integration.md`)
//!   iris --home                 what Win+E runs while "Open folders in Iris" is on: opens a window
//!                               like starting Iris (Settings › "New windows open to")
//!   iris --search <text>        a new window searching the whole computer for <text>
//!   iris --restore-explorer     undo the folder handler registration and turn the setting off
//!   iris --uninstall [--keep-settings] [--quiet] [--dry-run]
//!                               remove Iris from this PC (see `uninstall.rs`)
//!   iris --shell-host           (internal) hidden context menu process, see `shell_host.rs`
//!   iris --thumb-host           (internal) hidden video thumbnail process, see `thumb_host.rs`
//!   iris --video-host           (internal) hidden process playing Quick Look's videos, see `video_host.rs`
//!   iris --pick-file            (internal) one file dialog for Settings, see `platform/src/windows/picker.rs`
//!   iris -Embedding             (internal) COM starts Iris for the folder verbs, see
//!                               `platform/windows/folder_com.rs`
//!   iris --com-check            (internal) whether COM reaches that class
//!   iris --register-elevated "<exe>" / --unregister-elevated "<exe>"
//!                               (internal, run as administrator) that class for programs running
//!                               as administrator, see `platform/windows/machine_class.rs`
//!
//! By default the first Iris stays in the background after its last window closes, so later
//! launches only open a window without reinitializing the GPU. See `instance.rs`.

// Tests may unwrap and panic.
#![cfg_attr(
    test,
    expect(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::unwrap_in_result,
        clippy::panic,
        reason = "a failing test should stop right there"
    )
)]

// First, so the `tn!` macro is visible in every module below.
#[macro_use]
mod plural;

// The design system and widgets live in iris-ui; they keep their paths here (`crate::theme`).
use iris_ui::{
    a11y, components, keynav, motion, popup, reorder, scrollbar, slider, splitter, text_input,
    theme,
};

mod api;
mod api_host;
mod app_windows;
mod archive_password;
mod archive_tools;
mod assets;
mod bench;
mod bench_index;
mod bench_list;
mod brand;
mod build_info;
mod child_hosts;
mod cli;
mod cloud_places;
mod commands;
mod crashlog;
mod drive_check;
mod explorer;
mod extensions;
mod external;
mod folder_views;
mod follow_settings;
mod frame_probe;
mod global_hotkey;
mod global_search;
mod home;
mod instance;
mod launcher;
#[cfg(windows)]
mod legacy_tools;
mod localized;
mod media;
mod media_budget;
#[cfg_attr(
    all(not(windows), not(test)),
    expect(dead_code, reason = "what the menu host learns of a menu, on Windows")
)]
mod menu_names;
mod menu_order;
mod menu_pin_looks;
mod net_dialog;
mod onboarding;
mod op_center;
mod op_queue;
mod open_request;
mod own_commands;
mod page_filter;
mod palette;
mod video_conversion;
// Where Iris keeps its files; part of the platform layer (`platform/src/paths.rs`)
use platform::paths;
mod place_names;
mod platform;
#[cfg(feature = "plugins")]
mod plugins;
mod prefs;
mod press_guard;
mod profile_io;
mod properties;
mod quick_access;
mod recycle_bin;
mod redraw;
mod remote_shell;
mod resident;
mod resident_service;
mod saved_workspaces;
mod search_formats;
mod search_history;
mod session;
mod settings;
mod shelf;
mod shell;
mod shell_host;
mod spring;
mod tags;
mod thumb_host;
mod touch_hold;
mod tray;
#[cfg(windows)]
mod uninstall;
mod update;
mod update_guard;
mod update_quiet;
mod update_route;
mod update_sig;
mod video_host;
mod whats_new;
mod window_place;
mod workspace;

#[cfg(test)]
mod tests;

// UI string tables (locales/*.yml, embedded at compile time); falls back to English
rust_i18n::i18n!("locales", fallback = "en");

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, QuitMode};
use gpui_platform::application;
use iris_core::RealFs;

use crate::api_host::{run_api_cli, start_api};
use crate::app_windows::open_explorer;
use crate::assets::Assets;
use crate::bench::Bench;
use crate::child_hosts::{prewarm_shell_host, run_shell_host, run_thumb_host, run_video_host};
use crate::cli::{Args, BenchArg, edit_label, parse_args, text_args};
use crate::explorer::Services;
use crate::follow_settings::{
    follow_autostart_setting, follow_drive_removals, follow_jump_list, follow_language_setting,
    follow_menu_learning, follow_pin_identity, follow_start_menu_setting, follow_takeover_setting,
    follow_update_route, follow_win_e_hook, start_type_names,
};
use crate::instance::{OpenRequest, Page, Request};
use crate::open_request::{
    bring_forward_to_search, open_target, search_computer, shell_window, unix_ms_now,
};
use crate::platform::SystemShell;
use crate::resident_service::{
    HandOff, hand_off, quit_with_last_window_unless_resident, start_resident_service,
};
use crate::tray::install_tray;
use crate::window_place::use_mica;
use iris_core::takeover::Target;

/// Single binary: `iris.exe --indexd <command>` is the background service (iris-indexd) and opens
/// no window.
#[cfg(windows)]
const INDEXD_ARG: &str = "--indexd";

/// Runs Iris with this process's command line: what `iris.exe` does (its `main` only calls
/// this). Returns the process's exit code.
pub fn run() -> std::process::ExitCode {
    text_input::set_edit_labels(edit_label);
    let args = text_args();
    if args.get(1).map(String::as_str) == Some(update_guard::ARG) {
        return update_guard::watch();
    }
    // Old releases recognize --quit and ignore the extra argument. The
    // installer invokes this in the original user's session before replacement.
    if args.len() == 3 && args[1] == "--quit" && args[2] == "--prepare-update" {
        let Ok(exe) = std::env::current_exe() else {
            return std::process::ExitCode::FAILURE;
        };
        let stopped = instance::quit_resident_of(&exe, Duration::from_secs(10));
        return if !matches!(stopped, instance::Quit::StillRunning)
            && platform::takeover::pause_for_installer()
        {
            std::process::ExitCode::SUCCESS
        } else {
            std::process::ExitCode::FAILURE
        };
    }
    #[cfg(windows)]
    if args.get(1).map(String::as_str) == Some(crate::platform::sys::bitlocker::HELPER_ARG) {
        std::process::exit(crate::platform::sys::bitlocker::run_helper(&args[2..]));
    }
    #[cfg(windows)]
    if args.get(1).map(String::as_str) == Some(INDEXD_ARG) {
        return iris_indexd::cli::run(args[2..].to_vec(), Some(INDEXD_ARG));
    }
    // Before app_main: no log file (it would hold %LOCALAPPDATA%\Iris open), residency or window.
    #[cfg(windows)]
    if args.get(1).map(String::as_str) == Some(uninstall::ARG) {
        rust_i18n::set_locale(&platform::sys::ui_locale());
        return uninstall::run_cli(&args[2..]);
    }
    // `iris.exe --api <json>`: asks the running Iris, prints its reply and exits (`api.rs`).
    // `--api -` reads the request from stdin: Windows PowerShell 5.1 drops the quotes inside an
    // argument it passes to a program, so piping the JSON is the way that works everywhere.
    if args.get(1).map(String::as_str) == Some(api::ARG) {
        let json = match args.get(2).map(String::as_str) {
            Some("-") => {
                let mut bytes = Vec::new();
                if let Err(err) = std::io::Read::read_to_end(&mut std::io::stdin(), &mut bytes) {
                    log::warn!("reading the API request from stdin failed: {err}");
                }
                api::stdin_text(&bytes)
            }
            other => {
                let raw = platform::sys::raw_command_line();
                api::command_line_request(other.unwrap_or_default(), &raw)
            }
        };
        return run_api_cli(json.trim());
    }
    // The platform's own one-shot helpers (on Windows a Browse button's file dialog, and whether
    // the shell reaches Iris's folder-open COM class).
    if let Some(code) = platform::sys::run_helper(&args) {
        return code;
    }
    let mut args = parse_args();
    // As the folder handler the shell hands over every folder, virtual ones included: what Iris
    // can't show goes to Explorer right away, before anything is initialized.
    if let Some(target) = args.path.as_deref().and_then(Path::to_str) {
        match iris_core::takeover::route_argument(target) {
            iris_core::takeover::Route::Explorer(target) => {
                crashlog::init();
                log::info!("folder routing: Windows handles this Shell location");
                crashlog::flush(Duration::from_millis(200));
                platform::sys::open_in_explorer(&target);
                return std::process::ExitCode::SUCCESS;
            }
            // Home, This PC and Quick access are where File Explorer starts from Start or the
            // taskbar: File Explorer started on purpose stays File Explorer unless Win+E is meant to
            // open Iris too.
            iris_core::takeover::Route::Arke(Target::Home) if !settings::home_opens_arke() => {
                crashlog::init();
                log::info!("folder routing: the Win+E and File Explorer icon override is off");
                crashlog::flush(Duration::from_millis(200));
                platform::sys::open_in_explorer(target);
                return std::process::ExitCode::SUCCESS;
            }
            // Win+E, Start or the taskbar meant "open the file explorer": start like Iris itself
            // does, where Settings › "New windows open to" says (last tabs included) (#73).
            iris_core::takeover::Route::Arke(Target::Home) => {
                args.path = None;
            }
            iris_core::takeover::Route::Arke(Target::RecycleBin) => {
                args.path = None;
                args.page = Some(Page::RecycleBin);
            }
            iris_core::takeover::Route::Arke(Target::Folder(_)) => {}
        }
    }
    // Nothing else starts: no log file, tray, window or resident process.
    if args.restore_explorer {
        return if platform::takeover::restore_cli() {
            std::process::ExitCode::SUCCESS
        } else {
            std::process::ExitCode::FAILURE
        };
    }
    // Before anything in app_main: no log file, residency handoff, tray or window.
    if args.bench == Some(BenchArg::Index) {
        return bench_index::run(args.bench_out.as_deref());
    }
    if args.bench == Some(BenchArg::List) {
        return bench_list::run(args.path.as_deref(), args.bench_out.as_deref());
    }
    app_main(args);
    std::process::ExitCode::SUCCESS
}

#[expect(
    clippy::too_many_lines,
    reason = "Startup order (args, handoff to the resident process, window, settings-driven pieces) reads best top to bottom in one place"
)]
fn app_main(mut args: Args) {
    if run_shell_host() || run_thumb_host() || run_video_host() {
        return;
    }
    // Launched by the old version (auto-update): wait for it to exit before taking over residency.
    update::wait_for_previous(&text_args());
    let started_at = Instant::now();
    // A launch in the background opens no window; any it opens later is no cold start.
    if !args.background {
        explorer::mark_process_start(started_at);
    }
    let launched_unix_ms = unix_ms_now();
    crashlog::init();
    if args.embedding {
        log::info!("launch: folder COM activation");
    } else if args.background {
        log::info!("launch: --background");
    }
    // Before any window or the jump list: they go by Iris's AppUserModelID, and a window pinned to
    // the taskbar starts a plain Iris, not this process's command line (#589).
    platform::sys::take_taskbar_identity();
    platform::sys::refresh_ui_settings();
    rust_i18n::set_locale(&platform::sys::ui_locale());
    theme::set_mica_available(use_mica());
    // From here any filesystem call on this thread trips a debug assertion.
    iris_core::fs::mark_ui_thread();
    #[cfg(windows)]
    iris_core::fs::set_windows_share_check(platform::sys::is_windows_share);

    // Relative paths resolve against the launching process's cwd, so make them absolute before
    // handing off. std::path::absolute is string handling only (GetFullPathNameW) and never touches
    // the filesystem.
    if let Some(path) = &args.path
        && let Ok(abs) = std::path::absolute(path)
    {
        args.path = Some(abs);
    }

    // `iris --quit` (the installer before it replaces the exe): returns once the resident Iris is
    // gone, so its files are free.
    if args.quit {
        // Only this copy: the installer and uninstaller of one copy must not close another.
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        match instance::quit_resident_of(&exe, Duration::from_secs(10)) {
            instance::Quit::Gone => log::info!("--quit: resident Iris gone"),
            instance::Quit::StillRunning => log::info!("--quit: resident Iris still running"),
            instance::Quit::OtherCopy(other) => log::info!(
                "--quit: the resident Iris is another copy ({}), left running",
                other.display()
            ),
        }
        return;
    }
    // Started by Inno Setup with Windows' RedirectionGuard on (#406): start again through the
    // desktop shell without it, and exit. Here, after the one-shot commands the installer waits for
    // (`--quit` above, `--uninstall` in main), with the log open for why, and before this copy
    // opens a window or takes over residency, which the new copy does instead. Not when COM started
    // this copy (`-Embedding`): COM waits for this process to register its class, so a copy
    // started elsewhere would leave the caller waiting.
    if !args.embedding && platform::sys::restart_unguarded(settings::redirection_guard_by_policy) {
        crashlog::flush(Duration::from_millis(200));
        return;
    }
    // Started by the installer (#414): the same, so what it opens doesn't stay tied to Setup.
    if !args.embedding && platform::sys::restart_outside_setup(args.from_setup) {
        crashlog::flush(Duration::from_millis(200));
        return;
    }
    // Started as administrator while the shell isn't (a program running elevated opened a folder,
    // #451): hand over to the resident Iris as usual, but never become it. With none running, start
    // again as the user through the desktop shell before anything else
    // (`platform/src/windows/elevation.rs`). Not when COM started this copy, for the same reason as
    // above (and COM doesn't start it elevated: its class is per user).
    let admin = if args.embedding {
        platform::sys::ElevationPlan::Normal
    } else {
        platform::sys::elevation_plan()
    };
    let elevated = admin != platform::sys::ElevationPlan::Normal;
    let relaunch_tried = elevated && !instance::resident_exists();
    if relaunch_tried && platform::sys::start_unelevated(admin) {
        crashlog::flush(Duration::from_millis(200));
        return;
    }
    let linger = shell_window(&args);
    let listener = if args.background || args.embedding {
        // Background launch: if a resident process exists we're not needed; otherwise become
        // resident without a window. Started by COM, the folders come through the class.
        // Elevated, there is nothing to do (see above).
        match instance::listen() {
            Some(_) if elevated => return,
            Some(listener) => Some(listener),
            None if args.embedding => {
                platform::takeover::forward_until_idle();
                return;
            }
            None => return,
        }
    } else if args.resident || args.quit {
        let request = if args.quit {
            Request::Quit
        } else if let Some(text) = &args.search {
            Request::Search(text.clone())
        } else {
            Request::Open(OpenRequest {
                path: args.path.clone(),
                bench: args.window_bench(),
                bench_out: args.bench_out.clone(),
                launched_unix_ms,
                page: args.page,
                new_window: args.new_window || {
                    #[cfg(windows)]
                    {
                        args.path.is_none()
                            && args.page.is_none()
                            && crate::platform::sys::shift_down()
                    }
                    #[cfg(not(windows))]
                    {
                        false
                    }
                },
                from_handler: false,
            })
        };
        match hand_off(&request) {
            HandOff::Done => {
                // A "Show in folder" caller may still be selecting: stay until the stand-in
                // shell window is done.
                if let Some(linger) = linger {
                    linger.wait();
                }
                return;
            }
            // The resident Iris went away or doesn't answer: the copy started as the user deals
            // with it; failing that, a window here without residency.
            outcome if elevated => {
                // Closes the pipe first, so the new copy can become the resident Iris.
                drop(outcome);
                if !relaunch_tried && platform::sys::start_unelevated(admin) {
                    crashlog::flush(Duration::from_millis(200));
                    return;
                }
                None
            }
            HandOff::BecomeResident(listener) => Some(listener),
            HandOff::Standalone => None,
        }
    } else {
        None
    };
    if args.quit {
        log::info!("no resident Iris running");
        return;
    }

    let background = args.background || args.embedding;
    #[cfg(all(windows, debug_assertions))]
    if !background && args.window_bench().is_none() {
        crate::platform::sys::ensure_debug_console();
    }
    let bench = args
        .window_bench()
        .map(|mode| Bench::new(mode, args.bench_out));
    let start_path = args.path;
    let start_page = args.page;
    let start_search = args.search;
    let resident = listener.is_some();
    // From here on this process opens the window itself: its folder is listed while the rest of
    // the start goes on, most of which is making the graphics device. A benchmark measures the
    // pane's own listing.
    let ahead = start_path
        .as_deref()
        .filter(|_| !background && bench.is_none())
        .and_then(explorer::ahead::ColdStart::begin);
    // The folder verbs may call the resident Iris over COM (#340).
    if resident && bench.is_none() && platform::takeover::registration_allowed() {
        let _ = platform::takeover::serve();
    }
    log::info!(
        "{}",
        if resident {
            "resident mode"
        } else {
            "standalone mode"
        }
    );

    let guard = bench.is_none().then(update_guard::start).flatten();
    let app = application().with_assets(Assets);
    // gpui on Windows quits when the last window closes; resident mode decides when to quit itself.
    let app = if resident {
        app.with_quit_mode(QuitMode::Explicit)
    } else {
        app
    };
    app.run(move |cx: &mut App| {
        start_type_names(cx);
        // Read Windows Explorer's "New" (`ShellNew`) registry entries once at startup so the
        // context menu opens immediately without per-click COM latency.
        #[cfg(windows)]
        let _ = std::thread::Builder::new()
            .name("shell-new-cache".into())
            .spawn(crate::platform::sys::prefetch_new_items);
        platform::sys::sync_ui_settings(cx);
        frame_probe::init();
        // Settings load in the background; benchmarks neither read nor write, so test folders don't
        // land in Recent.
        let store = settings::SettingsStore::init(
            if bench.is_some() {
                None
            } else {
                settings::default_path()
            },
            cx,
        );
        // Keys, with the shortcuts changed in Settings
        commands::init(&store, cx);
        if bench.is_none() {
            extensions::start(
                extensions::Component::ArchiveTools,
                extensions::Action::Read,
                cx,
            );
        }
        // Per-folder views, next to the settings file; benchmarks keep them in memory only
        folder_views::FolderViewStore::init(
            if bench.is_some() {
                None
            } else {
                folder_views::default_path()
            },
            cx,
        );
        // What the user opens, for ranking "This PC" results; benchmarks keep it in memory only
        search_history::SearchHistory::init(
            if bench.is_some() {
                None
            } else {
                search_history::default_path()
            },
            cx,
        );
        // Saved workspaces, next to the settings file too
        saved_workspaces::WorkspaceStore::init(
            if bench.is_some() {
                None
            } else {
                saved_workspaces::default_path()
            },
            cx,
        );
        tags::init(bench.is_some(), cx);
        // The shelf, next to the settings file; benchmarks keep it in memory only
        shelf::ShelfStore::init(
            if bench.is_some() {
                None
            } else {
                shelf::default_path()
            },
            cx,
        );
        follow_language_setting(&store, cx);
        follow_update_route(&store, cx);
        let remotes = remote_shell::start(&store, cx);
        let services = Services {
            fs: Arc::new(iris_remote::RoutingFs::new(
                Arc::new(RealFs),
                Arc::clone(&remotes),
            )),
            shell: Arc::new(remote_shell::RemoteShell::new(
                Arc::new(SystemShell),
                Arc::clone(&remotes),
            )),
            remotes,
        };
        // The integration API (`api.rs`): `WM_COPYDATA` to any window, and the resident pipe.
        let api_queue = start_api(cx, &services);
        if bench.is_none() {
            follow_drive_removals(cx, &services);
        }
        if resident && bench.is_none() {
            cx.set_global(launcher::LauncherServices(services.clone()));
            let _ = launcher::install(&store, Arc::clone(&services.shell), cx);
            install_tray(cx, &services, &store);
            follow_autostart_setting(&store, &services, cx);
            follow_takeover_setting(&store, &services, cx);
            follow_win_e_hook(&store, &services, cx);
        }
        // The key that brings Iris forward from any program (#293); none is set by default.
        if bench.is_none() {
            let services = services.clone();
            global_hotkey::follow(
                &store,
                std::rc::Rc::new(global_hotkey::SystemBackend),
                move |cx| bring_forward_to_search(cx, &services),
                cx,
            );
        }
        // The shell registration follows the setting in every process that is running, resident
        // or not; only the resident Iris decides whether the folder verbs call it.
        let registration = bench
            .is_none()
            .then(|| platform::takeover::follow_registration(&store, resident, cx))
            .flatten();
        if bench.is_none() {
            follow_jump_list(&store, cx);
            follow_menu_learning(&store, cx);
            follow_start_menu_setting(&store, &services, cx);
            follow_pin_identity(&store, &services, cx);
        }
        // Global search: index only when enabled; not during benchmarks.
        if bench.is_none() {
            global_search::GlobalSearch::init_with_delay(
                Arc::clone(&services.fs),
                Arc::clone(&services.shell),
                global_search::Roots::LocalDrives,
                global_search::default_cache_path(),
                Some(std::time::Duration::from_secs(if background {
                    30
                } else {
                    3
                })),
                cx,
            );
            #[cfg(feature = "plugins")]
            plugins::install(&store, &services, resident, cx);
        }
        // Auto-update: clean up the old binary and check once when this process starts.
        // A download that is waiting (from before Windows restarted) waits again; with
        // automatic updates on it goes in when Iris quits (`update_quiet.rs`).
        if bench.is_none() {
            let (pending_tx, pending_rx) = flume::bounded(1);
            explorer::spawn_thread("update-cleanup", move || {
                let _ = pending_tx.send(update::clean_up_old());
            });
            update_quiet::mark_resident(resident, background);
            cx.on_app_quit(|cx| {
                update_quiet::on_quit(cx);
                platform::sys::before_quit();
                // The process ends right after: the last lines (why it quit) go in the file first.
                crashlog::flush(Duration::from_millis(200));
                async {}
            })
            .detach();
            if !resident {
                // gpui quits by itself when the last window closes here.
                cx.on_window_closed(|cx, _| {
                    if cx.windows().is_empty() {
                        update_quiet::note_quit(update_quiet::QuitReason::User);
                    }
                })
                .detach();
            }
            cx.spawn(async move |cx| {
                let pending = pending_rx.recv_async().await.ok().flatten();
                cx.update(move |cx| {
                    if let Some(file) = pending {
                        update_quiet::restore(file, cx);
                    }
                    update::check_at_startup(cx);
                });
            })
            .detach();
        }
        let benchmarking = bench.is_some();
        if let Some(listener) = listener {
            start_resident_service(cx, listener, services.clone(), api_queue);
            quit_with_last_window_unless_resident(cx);
            resident::watch(cx);
            if background {
                resident::enter(cx);
            }
        }
        if let Some(ahead) = &ahead {
            ahead.hand_to(cx);
        }
        let first_window_opened = if background {
            true
        } else if let Some(page) = start_page {
            open_target(cx, &services, page.target(), &[], None)
        } else {
            open_explorer(cx, &services, start_path, bench, started_at)
        };
        explorer::ahead::end(cx);
        if let Some(guard) = guard {
            if first_window_opened {
                update_guard::confirm(guard, registration, cx);
            } else {
                cx.quit();
                return;
            }
        }
        if !first_window_opened && !resident {
            cx.quit();
            return;
        }
        if let Some(text) = start_search.filter(|_| first_window_opened) {
            search_computer(cx, text);
        }
        if !benchmarking {
            prewarm_shell_host();
            // What the system drive's Recycle Bin holds, for the first delete (#379).
            platform::sys::warm_up_recycle_bin();
            // Give the first listing and the asynchronous settings load a head start.
            // In particular, don't scan archive scratch files during the first paint.
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(750))
                    .await;
                let pinned = cx.update(|cx| {
                    settings::SettingsStore::global(cx)
                        .read(cx)
                        .settings
                        .menu_pinned
                        .clone()
                });
                explorer::spawn_thread("menu-icons-load", move || {
                    menu_pin_looks::load(&pinned);
                    extensions::maintain_archive_cache();
                });
            })
            .detach();
        }
        if !background {
            cx.activate(true);
        }
    });
    explorer::preview::finish_office_previews();
}

#[cfg(all(windows, debug_assertions))]
pub use iris_platform::attach_parent_console;
