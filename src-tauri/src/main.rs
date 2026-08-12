// Prevents an additional console window for the release GUI application.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    codex_monitor_lib::run()
}
