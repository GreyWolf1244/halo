//! Tray icon: a ring that glows teal->violet while Halo is listening.

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

const ID: &str = "halo-tray";
static IDLE: &[u8] = include_bytes!("../icons/tray-idle.png");
static LISTENING: &[u8] = include_bytes!("../icons/tray-listening.png");
static PAUSED: &[u8] = include_bytes!("../icons/tray-paused.png");

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open Halo", true, None::<&str>)?;
    let pause = MenuItem::with_id(app, "pause", "Pause Halo", true, None::<&str>)?;
    let history = MenuItem::with_id(app, "history", "History", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Halo", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open, &history, &settings, &sep, &pause, &quit])?;
    TrayIconBuilder::with_id(ID)
        .icon(Image::from_bytes(IDLE)?)
        .tooltip("Halo: hold your key to dictate")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id().as_ref() {
            "open" => crate::show_main(app, None),
            "history" => crate::show_main(app, Some("history")),
            "settings" => crate::show_main(app, Some("settings")),
            "pause" => {
                let paused = crate::toggle_pause(app);
                if let Some(t) = app.tray_by_id(ID) {
                    let _ = t.set_icon(Image::from_bytes(if paused { PAUSED } else { IDLE }).ok());
                }
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                crate::show_main(tray.app_handle(), None);
            }
        })
        .build(app)?;
    Ok(())
}

pub fn set_listening(app: &AppHandle, on: bool) {
    let paused = app.try_state::<crate::AppState>().map(|s| s.settings.lock().unwrap().paused).unwrap_or(false);
    if let Some(t) = app.tray_by_id(ID) {
        let bytes = if on { LISTENING } else if paused { PAUSED } else { IDLE };
        let _ = t.set_icon(Image::from_bytes(bytes).ok());
        let _ = t.set_tooltip(Some(if on { "Halo is listening" } else { "Halo: hold your key to dictate" }));
    }
}

pub fn set_paused(app: &AppHandle, paused: bool) {
    if let Some(t) = app.tray_by_id(ID) {
        let _ = t.set_icon(Image::from_bytes(if paused { PAUSED } else { IDLE }).ok());
    }
}
