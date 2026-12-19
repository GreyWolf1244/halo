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
    #[cfg_attr(target_os = "linux", allow(dead_code))]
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
    // Linux: tao panics if the GDK window doesn't exist yet (not shown); the
    // input-region thread makes it click-through as soon as it is.
    #[cfg(not(target_os = "linux"))]
    let _ = w.set_ignore_cursor_events(true);
    #[cfg(target_os = "linux")]
    let layered = linux::make_layer(&w);
    #[cfg(not(target_os = "linux"))]
    let layered = false;
    if !layered {
        place(app, &w);
    }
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
#[cfg(not(target_os = "linux"))]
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

/// Linux: the global cursor position isn't available on Wayland, so instead
/// of watching the mouse, the window's input region is set to the pill's
/// hitbox (the rest of the screen stays click-through), or the whole window
/// while dragging.
#[cfg(target_os = "linux")]
pub fn start_hit_test(app: AppHandle) {
    std::thread::Builder::new()
        .name("halo-overlay-region".into())
        .spawn(move || {
            let mut last: Option<linux::Region> = None;
            loop {
                std::thread::sleep(Duration::from_millis(30));
                let Some(w) = app.get_webview_window(LABEL) else { continue };
                let st = app.state::<crate::AppState>();
                let o = &st.overlay;
                let want = if o.dragging.load(Ordering::SeqCst) {
                    linux::Region::All
                } else if o.interactive.load(Ordering::SeqCst) && !o.locked.load(Ordering::SeqCst) {
                    let (x, y, w_, h) = *o.hitbox.lock().unwrap();
                    linux::Region::Rect(x.floor() as i32, y.floor() as i32, w_.ceil() as i32, h.ceil() as i32)
                } else {
                    linux::Region::Empty
                };
                if last != Some(want) {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let w2 = w.clone();
                    let _ = w.run_on_main_thread(move || {
                        let _ = tx.send(linux::set_region(&w2, want));
                    });
                    // Only remember it once GTK actually applied it (the window may not be mapped yet).
                    if rx.recv_timeout(Duration::from_millis(500)).unwrap_or(false) {
                        last = Some(want);
                    }
                }
            }
        })
        .ok();
}

#[cfg(target_os = "linux")]
mod linux {
    use gtk::prelude::*;
    use tauri::WebviewWindow;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Region {
        Empty,
        All,
        Rect(i32, i32, i32, i32),
    }

    pub fn set_region(w: &WebviewWindow, r: Region) -> bool {
        let Ok(win) = w.gtk_window() else { return false };
        let Some(gdk) = win.window() else { return false };
        match r {
            Region::All => gdk.input_shape_combine_region(&gtk::cairo::Region::create_rectangle(&gtk::cairo::RectangleInt::new(0, 0, 100_000, 100_000)), 0, 0),
            Region::Empty => gdk.input_shape_combine_region(&gtk::cairo::Region::create(), 0, 0),
            Region::Rect(x, y, w, h) => gdk.input_shape_combine_region(&gtk::cairo::Region::create_rectangle(&gtk::cairo::RectangleInt::new(x, y, w.max(1), h.max(1))), 0, 0),
        }
        true
    }

    /// On KDE / wlroots Wayland: make the pill window a layer-shell overlay so
    /// it stays above everything (fullscreen apps included) and covers the
    /// usable screen area. Returns false when not in layer-shell mode.
    pub fn make_layer(w: &WebviewWindow) -> bool {
        if halo_linux::desktop::overlay_mode() != "layer-shell" {
            return false;
        }
        let Ok(win) = w.gtk_window() else { return false };
        use gtk::glib::translate::ToGlibPtr;
        let was_visible = win.is_visible();
        win.hide();
        if win.is_realized() {
            win.unrealize();
        }
        let ptr: *mut gtk::ffi::GtkWindow = win.upcast_ref::<gtk::Window>().to_glib_none().0;
        let ok = unsafe { halo_linux::desktop::make_layer_overlay(ptr as *mut std::ffi::c_void) };
        if !ok {
            eprintln!("[halo] layer-shell unavailable; the pill is a normal window");
        }
        if was_visible {
            win.show_all();
        }
        ok
    }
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
