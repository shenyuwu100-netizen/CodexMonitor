use tauri::image::Image;
use tauri::menu::{Menu, MenuEvent, MenuItemBuilder, PredefinedMenuItem};
use tauri::tray::{MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Runtime};

const TRAY_ID: &str = "codex-monitor-windows-tray";
const SHOW_MONITOR_ID: &str = "tray_show_monitor";
const QUIT_ID: &str = "tray_quit";

/// Installs the monitor tray icon and its minimal context menu.
pub(crate) fn initialize<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let show_monitor = MenuItemBuilder::with_id(SHOW_MONITOR_ID, "显示监控器").build(app)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItemBuilder::with_id(QUIT_ID, "退出").build(app)?;
    let menu = Menu::new(app)?;
    menu.append(&show_monitor)?;
    menu.append(&separator)?;
    menu.append(&quit)?;

    TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("Codex Monitor")
        .show_menu_on_left_click(false)
        .icon(load_tray_icon()?)
        .on_menu_event(handle_menu_event::<R>)
        .on_tray_icon_event(handle_tray_icon_event::<R>)
        .build(app)?;

    Ok(())
}

/// Restores and focuses the primary monitor window when it already exists.
pub(crate) fn show_main_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn handle_menu_event<R: Runtime>(app: &AppHandle<R>, event: MenuEvent) {
    match event.id().as_ref() {
        SHOW_MONITOR_ID => show_main_window(app),
        QUIT_ID => app.exit(0),
        _ => {}
    }
}

fn handle_tray_icon_event<R: Runtime>(tray: &TrayIcon<R>, event: TrayIconEvent) {
    if matches!(
        event,
        TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        }
    ) {
        show_main_window(tray.app_handle());
    }
}

fn load_tray_icon() -> tauri::Result<Image<'static>> {
    Image::from_bytes(include_bytes!("../../icons/tray-icon.png")).map(|image| image.to_owned())
}
