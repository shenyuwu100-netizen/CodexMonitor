use std::sync::Arc;

use tauri::{AppHandle, Manager, State};

use super::manager::MonitorManager;
use super::types::MonitorSnapshot;

#[tauri::command]
pub(crate) async fn monitor_get_snapshot(
    state: State<'_, Arc<MonitorManager>>,
) -> Result<MonitorSnapshot, String> {
    Ok(state.snapshot().await)
}

#[tauri::command]
pub(crate) async fn monitor_refresh(
    state: State<'_, Arc<MonitorManager>>,
) -> Result<MonitorSnapshot, String> {
    Ok(Arc::clone(state.inner()).refresh_all().await)
}

#[tauri::command]
pub(crate) async fn monitor_set_always_on_top(
    enabled: bool,
    app: AppHandle,
    state: State<'_, Arc<MonitorManager>>,
) -> Result<MonitorSnapshot, String> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "监控窗口不可用".to_string())?;
    window
        .set_always_on_top(enabled)
        .map_err(|error| error.to_string())?;
    Ok(state.set_always_on_top(enabled).await)
}

#[tauri::command]
pub(crate) fn monitor_hide_to_tray(app: AppHandle) -> Result<(), String> {
    app.get_webview_window("main")
        .ok_or_else(|| "监控窗口不可用".to_string())?
        .hide()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) fn monitor_minimize(app: AppHandle) -> Result<(), String> {
    app.get_webview_window("main")
        .ok_or_else(|| "监控窗口不可用".to_string())?
        .minimize()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn monitor_quit(
    app: AppHandle,
    state: State<'_, Arc<MonitorManager>>,
) -> Result<(), String> {
    state.shutdown().await;
    app.exit(0);
    Ok(())
}
