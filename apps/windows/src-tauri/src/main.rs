// Prevents an extra console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    // Asked by the uninstaller: no window, no database, nothing forwarded to a running Tomi.
    match tomi_windows_lib::maintenance() {
        Some(true) => ExitCode::SUCCESS,
        Some(false) => ExitCode::FAILURE,
        None => {
            tomi_windows_lib::run();
            ExitCode::SUCCESS
        }
    }
}
