//! Linux (X11 and XWayland): make sure the main window really gets the
//! keyboard when Halo opens it, and that the pill never does.
//!
//! Tauri's `set_focus()` is a no-op right after `show()` (the show is still
//! queued, so the window isn't "visible" yet), and a plain
//! `gtk_window_present()` with no timestamp is ignored by window managers with
//! focus-stealing prevention (xfwm4). So once the window is mapped, ask for
//! activation with a real timestamp (the launch click's, from the startup
//! notification id, or the X server's) and, if that is ignored, the way a
//! taskbar does. Stops as soon as GTK says the window is active (usually it
//! already is), then makes sure the webview has the keyboard inside it.

use gtk::glib;
use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;
use tauri::{AppHandle, Manager, WebviewWindow};

fn x11_window(w: &WebviewWindow) -> Option<(gtk::ApplicationWindow, gdkx11::X11Window)> {
    let win = w.gtk_window().ok()?;
    let gdk = win.window()?;
    let x = gdk.downcast::<gdkx11::X11Window>().ok()?;
    Some((win, x))
}

/// The pill: WM_HINTS input = False and no WM_TAKE_FOCUS, before it is ever
/// mapped (and again on every realize), so no window manager can make it the
/// active window. GTK alone always advertises WM_TAKE_FOCUS, which xfwm4 reads
/// as "focusable" even with accept-focus off.
pub fn make_unfocusable(w: &WebviewWindow) {
    let Ok(win) = w.gtk_window() else { return };
    win.set_accept_focus(false);
    win.set_focus_on_map(false);
    win.set_skip_pager_hint(true);
    let apply = |win: &gtk::ApplicationWindow| {
        let Some(gdk) = win.window() else { return };
        let Ok(x) = gdk.downcast::<gdkx11::X11Window>() else { return };
        if let Err(e) = halo_linux::make_unfocusable(x.xid() as u32) {
            eprintln!("[halo] pill focus hints: {e}");
        }
    };
    if win.is_realized() {
        apply(&win);
    }
    win.connect_realize(move |win| apply(win));
}

/// Give the main window the keyboard once it is on screen.
pub fn activate(app: &AppHandle, label: &str) {
    let app2 = app.clone();
    let label = label.to_string();
    let _ = app.run_on_main_thread(move || {
        let Some(w) = app2.get_webview_window(&label) else { return };
        let Ok(win) = w.gtk_window() else { return };
        let tick = Rc::new(Cell::new(0u32));
        let tries = Rc::new(Cell::new(0u32));
        let used_launch_time = Rc::new(Cell::new(false));
        glib::timeout_add_local(Duration::from_millis(100), move || {
            let n = tick.get() + 1;
            tick.set(n);
            if win.is_active() {
                // The window has the keyboard; make sure the page inside does.
                let _ = w.with_webview(|wv| {
                    let v = wv.inner();
                    if !v.has_focus() {
                        v.grab_focus();
                    }
                });
                if n > 1 {
                    eprintln!("[halo] main window focused after {} ms", n * 100);
                }
                return glib::ControlFlow::Break;
            }
            if n > 30 {
                eprintln!("[halo] main window didn't get the keyboard (input focus on {:#x})", halo_linux::input_focus());
                return glib::ControlFlow::Break;
            }
            // Not on screen yet; or not an X11 window (Wayland activates on its own).
            if !win.is_realized() || !win.is_mapped() {
                return glib::ControlFlow::Continue;
            }
            let Some((win, x)) = x11_window(&w) else { return glib::ControlFlow::Break };
            let a = tries.get() + 1;
            tries.set(a);
            // A real timestamp: the launch click's for the first request, then the X server's.
            let time = || match halo_linux::desktop::launch_time() {
                Some(t) if !used_launch_time.replace(true) => t,
                _ => gdkx11::x11_get_server_time(&x),
            };
            match a {
                // Mapped: ask the normal way.
                1 | 2 => win.present_with_time(time()),
                // Still not active: ask like a taskbar does.
                3 | 6 | 9 => {
                    if let Err(e) = halo_linux::activate_window(x.xid() as u32, time(), true) {
                        eprintln!("[halo] activate main window: {e}");
                    }
                }
                _ => {}
            }
            glib::ControlFlow::Continue
        });
    });
}
