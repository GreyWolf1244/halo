//! The pill overlay: one transparent, always-on-top, never-focused window
//! covering the work area of the primary monitor. It ignores the mouse
//! everywhere except over the pill itself: a small thread watches the cursor
//! and turns click-through off only while the cursor is over the pill's
//! hitbox (reported by the page) or a drag is in progress.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const LABEL: &str = "overlay";

#[derive(Default)]
pub struct OverlayState {
    /// Pill rect in CSS px relative to the overlay window, plus a margin.
    pub hitbox: Mutex<(f64, f64, f64, f64)>,
    pub interactive: AtomicBool,
    pub dragging: AtomicBool,
    pub locked: AtomicBool,
    ignoring: AtomicBool,
}

pub fn ensure(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(w) = app.get_webview_window(LABEL) {
        return Ok(w);
    }
    let w = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("overlay.html".into()))
        .title("Halo pill")
        .inner_size(800.0, 600.0)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .focused(false)
        .focusable(false)
        .use_https_scheme(true)
        .visible(false)
        .build()?;
    let _ = w.set_ignore_cursor_events(true);
    place(app, &w);
    show(&w);
    Ok(w)
}

/// Cover the primary monitor's work area (not the taskbar).
pub fn place(app: &AppHandle, w: &WebviewWindow) {
    let monitor = w.primary_monitor().ok().flatten().or_else(|| app.get_webview_window("main").and_then(|m| m.current_monitor().ok().flatten()));
    if let Some(m) = monitor {
        let area = m.work_area();
        let _ = w.set_position(PhysicalPosition::new(area.position.x, area.position.y));
        let _ = w.set_size(PhysicalSize::new(area.size.width, area.size.height));
    }
}

/// Watch the cursor and toggle click-through.
pub fn start_hit_test(app: AppHandle) {
    std::thread::Builder::new()
        .name("halo-overlay-hit".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(30));
            let Some(w) = app.get_webview_window(LABEL) else { continue };
            let st = app.state::<crate::AppState>();
            let o = &st.overlay;
            let mut want_mouse = o.dragging.load(Ordering::SeqCst);
            if !want_mouse && o.interactive.load(Ordering::SeqCst) && !o.locked.load(Ordering::SeqCst) {
                if let (Ok(c), Ok(pos), Ok(scale)) = (app.cursor_position(), w.outer_position(), w.scale_factor()) {
                    let x = (c.x - pos.x as f64) / scale;
                    let y = (c.y - pos.y as f64) / scale;
                    let (hx, hy, hw, hh) = *o.hitbox.lock().unwrap();
                    want_mouse = x >= hx && x <= hx + hw && y >= hy && y <= hy + hh;
                }
            }
            let ignore = !want_mouse;
            if o.ignoring.swap(ignore, Ordering::SeqCst) != ignore {
                let _ = w.set_ignore_cursor_events(ignore);
            }
        })
        .ok();
}

#[cfg(target_os = "windows")]
pub fn show(w: &WebviewWindow) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNOACTIVATE};
    if let Ok(h) = w.hwnd() {
        let hwnd = h.0 as windows_sys::Win32::Foundation::HWND;
        unsafe {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn show(w: &WebviewWindow) {
    let _ = w.show();
}
