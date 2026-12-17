//! `iris.exe`. Everything is in the library (`iris_app`, `lib.rs`); this only starts it, so
//! tests and benchmarks can use the same code.

// Shell launches (including the short-lived Win+E relay) must never create a console.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    // Keep debug output when launched from a terminal without allocating a console.
    #[cfg(all(windows, debug_assertions))]
    iris_platform::windows::process::attach_parent_console();
    iris_app::run()
}
