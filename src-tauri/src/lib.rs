use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::{Manager, RunEvent, WindowEvent};

mod monitor;
mod shared;

use monitor::commands::{
    monitor_get_snapshot, monitor_hide_to_tray, monitor_minimize, monitor_quit, monitor_refresh,
    monitor_set_always_on_top,
};
use monitor::manager::MonitorManager;

static EXIT_CLEANUP_STARTED: AtomicBool = AtomicBool::new(false);

pub fn run() {
    let window_state_flags = tauri_plugin_window_state::StateFlags::POSITION
        | tauri_plugin_window_state::StateFlags::SIZE;
    let app = tauri::Builder::default()
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(window_state_flags)
                .build(),
        )
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .setup(|app| {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| ".".into()));
            let manager = MonitorManager::new(app.handle().clone(), app_data_dir);
            let always_on_top = tauri::async_runtime::block_on(manager.snapshot()).always_on_top;
            app.manage(Arc::clone(&manager));
            monitor::tray::initialize(&app.handle())?;
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_always_on_top(always_on_top);
            }
            manager.start();
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            monitor_get_snapshot,
            monitor_refresh,
            monitor_set_always_on_top,
            monitor_hide_to_tray,
            monitor_minimize,
            monitor_quit,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build Codex realtime monitor");

    app.run(|app_handle, event| {
        if let RunEvent::ExitRequested { api, .. } = event {
            if !EXIT_CLEANUP_STARTED.swap(true, Ordering::SeqCst) {
                api.prevent_exit();
                let app_handle = app_handle.clone();
                tauri::async_runtime::spawn(async move {
                    let manager = app_handle.state::<Arc<MonitorManager>>();
                    manager.shutdown().await;
                    app_handle.exit(0);
                });
            }
        }
    });
}
