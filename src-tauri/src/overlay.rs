//! The pill overlay window. Two ways to show it:
//!
//! - "canvas" (Windows, and KDE/wlroots Wayland through layer-shell): one
//!   transparent, always-on-top, never-focused window covering the work area.
//!   The page draws the pill inside it and only the pill takes the mouse.
//!   Those compositors always composite, so transparency is reliable.
//! - "tight" (Linux X11, including XWayland): the window is only as big as the
//!   pill and moves/resizes with it every animation frame. On X11 a big
//!   transparent window is fragile: WebKitGTK only repaints what changed, and
//!   with some window managers (xfwm4) the old frames stay on screen until a
//!   full repaint, so a moving pill leaves trails. A tight window has almost no
//!   transparent area; on top of that its X shape is cut to the pill's rounded
//!   outline (nothing outside it can ever show), and when no compositing
//!   manager is running (no owner of _NET_WM_CM_S0, i.e. GDK says the screen
//!   isn't composited) or the Compatibility pill setting is on, the page draws
//!   a fully opaque pill and needs no alpha at all.

use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const LABEL: &str = "overlay";

/// What the page needs to know to draw the pill.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Info {
    /// "canvas" | "tight"
    pub mode: &'static str,
    /// Per-pixel alpha works (a compositor is running and the user didn't ask for the solid pill).
    pub alpha: bool,
    /// Work area in logical px (tight mode positions the window inside it).
    pub area: [f64; 4],
}

#[derive(Default)]
pub struct OverlayState {
    /// Pill rect in CSS px relative to the overlay window, plus a margin.
    pub hitbox: Mutex<(f64, f64, f64, f64)>,
    pub interactive: AtomicBool,
    pub dragging: AtomicBool,
    pub locked: AtomicBool,
    pub info: Mutex<Info>,
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    ignoring: AtomicBool,
    /// Latest requested window frame (tight mode), applied on the main thread.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    frame: Mutex<Option<Frame>>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    frame_pending: AtomicBool,
}

/// A window frame request from the page: the window's box in work-area
/// logical px, and the rounded rects (box-local) that make up its shape.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// [x, y, w, h, radius] each.
    pub shapes: Vec<[f64; 5]>,
}

fn tight_mode() -> bool {
    #[cfg(target_os = "linux")]
    {
        matches!(halo_linux::desktop::overlay_mode(), "x11" | "xwayland")
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

pub fn ensure(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(w) = app.get_webview_window(LABEL) {
        return Ok(w);
    }
    let tight = tight_mode();
    let (iw, ih) = if tight { (120.0, 46.0) } else { (800.0, 600.0) };
    let w = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("overlay.html".into()))
        .title("Halo pill")
        .inner_size(iw, ih)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .resizable(tight)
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
    // Never the keyboard's: not on map, not on click, not as the active window.
    #[cfg(target_os = "linux")]
    crate::focus::make_unfocusable(&w);
    #[cfg(not(target_os = "linux"))]
    let layered = false;
    if tight {
        #[cfg(target_os = "linux")]
        linux::setup_tight(app, &w);
    } else if !layered {
        place(app, &w);
    }
    if !tight {
        let size = w.inner_size().ok();
        let scale = w.scale_factor().unwrap_or(1.0);
        let (aw, ah) = size.map(|s| (s.width as f64 / scale, s.height as f64 / scale)).unwrap_or((iw, ih));
        *app.state::<crate::AppState>().overlay.info.lock().unwrap() = Info { mode: "canvas", alpha: true, area: [0.0, 0.0, aw, ah] };
    }
    show(&w);
    Ok(w)
}

pub fn info(app: &AppHandle) -> Info {
    app.state::<crate::AppState>().overlay.info.lock().unwrap().clone()
}

/// Re-evaluate the drawing mode (compositor came or went, Compatibility pill
/// setting changed) and tell the page.
pub fn refresh(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    {
        if tight_mode() {
            let a = app.clone();
            let _ = app.run_on_main_thread(move || linux::update_info(&a));
            return;
        }
    }
    let _ = app.emit_to(LABEL, "halo://overlay", info(app));
}

/// Tight mode: move/resize/shape the window. Requests are coalesced; only the
/// latest is applied, on the GTK main thread.
pub fn frame(app: &AppHandle, f: Frame) {
    #[cfg(target_os = "linux")]
    {
        if !tight_mode() {
            return;
        }
        let st = app.state::<crate::AppState>();
        *st.overlay.frame.lock().unwrap() = Some(f);
        if st.overlay.frame_pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let a = app.clone();
        let _ = app.run_on_main_thread(move || {
            let st = a.state::<crate::AppState>();
            st.overlay.frame_pending.store(false, Ordering::SeqCst);
            let f = st.overlay.frame.lock().unwrap().take();
            if let (Some(f), Some(w)) = (f, a.get_webview_window(LABEL)) {
                linux::apply_frame(&a, &w, &f);
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (app, f);
}

/// A drag started or ended on the pill. Tight mode: the pointer soon leaves
/// the small window, so follow the global pointer from here and send it to
/// the page ("halo://pointer", work-area logical px) until the button is up.
pub fn drag(app: &AppHandle, active: bool) {
    let st = app.state::<crate::AppState>();
    st.overlay.dragging.store(active, Ordering::SeqCst);
    #[cfg(target_os = "linux")]
    {
        static POLLING: AtomicBool = AtomicBool::new(false);
        if !active || !tight_mode() || POLLING.swap(true, Ordering::SeqCst) {
            return;
        }
        let a = app.clone();
        let spawned = std::thread::Builder::new().name("halo-pill-drag".into()).spawn(move || {
            let scale = a.get_webview_window(LABEL).and_then(|w| w.scale_factor().ok()).unwrap_or(1.0);
            if let Some(p) = halo_linux::Pointer::open() {
                let started = std::time::Instant::now();
                let mut last: Option<(i32, i32, bool)> = None;
                loop {
                    let st = a.state::<crate::AppState>();
                    if !st.overlay.dragging.load(Ordering::SeqCst) {
                        break;
                    }
                    let Some(q) = p.query() else { break };
                    if last != Some(q) {
                        last = Some(q);
                        let area = st.overlay.info.lock().unwrap().area;
                        let v = serde_json::json!({ "x": q.0 as f64 / scale - area[0], "y": q.1 as f64 / scale - area[1], "down": q.2 });
                        let _ = a.emit_to(LABEL, "halo://pointer", v);
                    }
                    // Let go (give the press a moment to register first).
                    if !q.2 && started.elapsed() > Duration::from_millis(60) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(8));
                }
            }
            POLLING.store(false, Ordering::SeqCst);
        });
        if spawned.is_err() {
            POLLING.store(false, Ordering::SeqCst);
        }
    }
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
                #[cfg(target_os = "windows")]
                set_click_through(&w, ignore);
                #[cfg(not(target_os = "windows"))]
                let _ = w.set_ignore_cursor_events(ignore);
            }
            #[cfg(target_os = "windows")]
            {
                // About once a second, make sure it is still up.
                static TICK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                if TICK.fetch_add(1, Ordering::Relaxed) % 33 == 0 {
                    keep_shown(&w);
                }
            }
        })
        .ok();
}

/// Linux: the global cursor position isn't available on Wayland, so instead
/// of watching the mouse, the window's input region is set to the pill's
/// hitbox (the rest of the window stays click-through), or the whole window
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
    use super::{Frame, Info};
    use gtk::prelude::*;
    use std::sync::Mutex;
    use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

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

    /// Geometry last applied to the GTK window (x, y, w, h) and its shape.
    static APPLIED: Mutex<Option<((i32, i32, i32, i32), Vec<[i32; 5]>)>> = Mutex::new(None);

    fn compat_on(app: &AppHandle) -> bool {
        let st = app.state::<crate::AppState>();
        let m = st.settings.lock().unwrap().linux_pill_mode.clone();
        m == "compat" || m == "xwayland"
    }

    fn work_area(win: &gtk::ApplicationWindow) -> [f64; 4] {
        let display = win.display();
        let mon = display.primary_monitor().or_else(|| display.monitor(0));
        match mon {
            Some(m) => {
                let r = m.workarea();
                [r.x() as f64, r.y() as f64, r.width() as f64, r.height() as f64]
            }
            None => [0.0, 0.0, 1280.0, 800.0],
        }
    }

    pub fn update_info(app: &AppHandle) {
        let Some(w) = app.get_webview_window(super::LABEL) else { return };
        let Ok(win) = w.gtk_window() else { return };
        let composited = WidgetExt::screen(&win).map(|s| s.is_composited()).unwrap_or(false);
        let info = Info { mode: "tight", alpha: composited && !compat_on(app), area: work_area(&win) };
        eprintln!("[halo] pill: tight window, compositor {}, alpha {}", if composited { "on" } else { "off" }, info.alpha);
        *app.state::<crate::AppState>().overlay.info.lock().unwrap() = info.clone();
        let _ = app.emit_to(super::LABEL, "halo://overlay", info);
    }

    /// Tight mode setup (main thread): no GPU compositing in this webview (it
    /// is what leaves stale frames behind in a transparent X11 window), follow
    /// the compositor coming and going, start with an empty shape until the
    /// page sends the first frame.
    pub fn setup_tight(app: &AppHandle, w: &WebviewWindow) {
        let _ = w.with_webview(|wv| {
            use webkit2gtk::{SettingsExt, WebViewExt};
            let v = wv.inner();
            if let Some(s) = WebViewExt::settings(&v) {
                s.set_hardware_acceleration_policy(webkit2gtk::HardwareAccelerationPolicy::Never);
            }
            v.reload();
        });
        if let Ok(win) = w.gtk_window() {
            win.set_accept_focus(false);
            if let Some(screen) = WidgetExt::screen(&win) {
                let a = app.clone();
                screen.connect_composited_changed(move |_| update_info(&a));
            }
            // Never let old pixels show outside what the page draws.
            win.connect_draw(|_, cr| {
                cr.set_operator(gtk::cairo::Operator::Clear);
                let _ = cr.paint();
                cr.set_operator(gtk::cairo::Operator::Over);
                gtk::glib::Propagation::Proceed
            });
        }
        update_info(app);
    }

    pub fn apply_frame(app: &AppHandle, w: &WebviewWindow, f: &Frame) {
        let Ok(win) = w.gtk_window() else { return };
        let area = app.state::<crate::AppState>().overlay.info.lock().unwrap().area;
        let geo = ((area[0] + f.x).round() as i32, (area[1] + f.y).round() as i32, f.w.round().max(1.0) as i32, f.h.round().max(1.0) as i32);
        let shapes: Vec<[i32; 5]> = f.shapes.iter().map(|s| [s[0].round() as i32, s[1].round() as i32, s[2].round() as i32, s[3].round() as i32, s[4].round() as i32]).collect();
        let mut applied = APPLIED.lock().unwrap();
        let (old_geo, old_shapes) = applied.clone().unwrap_or(((i32::MIN, 0, 0, 0), vec![]));
        if (geo.2, geo.3) != (old_geo.2, old_geo.3) {
            win.set_size_request(geo.2, geo.3);
            win.resize(geo.2, geo.3);
        }
        if (geo.0, geo.1) != (old_geo.0, old_geo.1) {
            win.move_(geo.0, geo.1);
        }
        if shapes != old_shapes || old_geo.0 == i32::MIN {
            let mut rects = vec![];
            for s in &shapes {
                for (x, y, w, h) in halo_linux::shape::rounded_rows(s[0], s[1], s[2], s[3], s[4] as f64) {
                    rects.push(gtk::cairo::RectangleInt::new(x, y, w, h));
                }
            }
            let region = if rects.is_empty() { gtk::cairo::Region::create() } else { gtk::cairo::Region::create_rectangles(&rects) };
            // Set on the widget so GTK keeps it across re-realizes.
            win.shape_combine_region(Some(&region));
        }
        *applied = Some((geo, shapes));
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

/// Windows: show without activating (the main window keeps the keyboard).
///
/// tao never learns about this show, so tao must not touch the window's
/// styles afterwards: any tao style change re-applies its own idea of the
/// window ("hidden") and calls ShowWindow(SW_HIDE). Through v0.1.3 the
/// click-through toggle went through tao (set_ignore_cursor_events), so the
/// first time the cursor passed over the pill it vanished for good. Click-
/// through is now toggled here directly (`set_click_through`).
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

/// Windows: click-through on or off, set directly on the window (never through
/// tao; see `show`).
///
/// On: WS_EX_LAYERED | WS_EX_TRANSPARENT, which passes the mouse to whatever
/// is underneath. Off: BOTH styles go, exactly the state tao itself gives a
/// transparent window that takes the mouse.
///
/// v0.1.4/v0.1.5 only removed WS_EX_TRANSPARENT and left the window layered.
/// A layered window that never had SetLayeredWindowAttributes or
/// UpdateLayeredWindow called on it (tao calls neither) is hit-tested by the
/// alpha of its own redirection surface, and WebView2 draws the page
/// somewhere else (its own child/visual), so that surface is fully
/// transparent: every pixel of the pill let the mouse straight through and
/// the pill could not be grabbed (Windows only; CI drag test).
///
/// SWP_FRAMECHANGED makes Windows pick up the new extended style now;
/// SWP_ASYNCWINDOWPOS keeps this (non-UI) thread from waiting on the UI
/// thread. Neither shows, hides, moves nor re-orders the window.
#[cfg(target_os = "windows")]
fn set_click_through(w: &WebviewWindow, on: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
        SWP_NOSIZE, SWP_NOZORDER, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };
    // HALO_PILL_KEEP_LAYERED=1: the v0.1.4/v0.1.5 behaviour (CI diagnostics only).
    static KEEP_LAYERED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let keep_layered = *KEEP_LAYERED.get_or_init(|| std::env::var_os("HALO_PILL_KEEP_LAYERED").is_some());
    if let Ok(h) = w.hwnd() {
        let hwnd = h.0 as windows_sys::Win32::Foundation::HWND;
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let new = if on {
                ex | WS_EX_TRANSPARENT | WS_EX_LAYERED
            } else if keep_layered {
                (ex | WS_EX_LAYERED) & !WS_EX_TRANSPARENT
            } else {
                ex & !(WS_EX_TRANSPARENT | WS_EX_LAYERED)
            };
            if new != ex {
                SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new as isize);
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS,
                );
            }
            if crate::pipeline::debug_keys() {
                eprintln!("[halo] pill: click-through {} ex=0x{:08x} -> 0x{:08x}", if on { "on" } else { "off" }, ex, new);
            }
        }
    }
}

/// Windows: if anything ever hides the pill window, show it again (checked
/// about once a second by the hit-test thread).
#[cfg(target_os = "windows")]
fn keep_shown(w: &WebviewWindow) {
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;
    if let Ok(h) = w.hwnd() {
        let hwnd = h.0 as windows_sys::Win32::Foundation::HWND;
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            eprintln!("[halo] pill: window was hidden; showing it again");
            show(w);
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn show(w: &WebviewWindow) {
    let _ = w.show();
}
