//! Desktop integration that must happen without a terminal:
//! - choose how the pill overlay is shown (layer-shell on KDE/wlroots Wayland,
//!   XWayland on GNOME Wayland, plain X11 on X11) before GTK starts;
//! - put a launcher entry and icon in ~/.local/share so Halo shows up in the
//!   app menu and the portal dialogs can name it;
//! - talk to gtk-layer-shell (loaded at runtime, bundled in the AppImage).

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static MODE: OnceLock<&'static str> = OnceLock::new();

/// "layer-shell" | "xwayland" | "x11" | "window"
pub fn overlay_mode() -> &'static str {
    MODE.get().copied().unwrap_or("x11")
}

fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(".local/share"))
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// The pill-mode setting, read straight from settings.json (GTK isn't up yet).
fn pill_mode_setting(app_id: &str) -> String {
    let p = data_home().join(app_id).join("settings.json");
    std::fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("linux_pill_mode").and_then(|m| m.as_str()).map(String::from))
        .unwrap_or_else(|| "auto".into())
}

/// Call first thing in main(), before Tauri/GTK start.
static LAUNCH_TIME: OnceLock<u32> = OnceLock::new();

/// The X timestamp of the click that launched Halo, from the startup
/// notification id a file manager or menu passes (DESKTOP_STARTUP_ID=..._TIME<n>).
/// GTK takes the variable away when it starts, so `prepare` keeps it.
pub fn launch_time() -> Option<u32> {
    LAUNCH_TIME.get().copied()
}

fn parse_launch_time(id: &str) -> Option<u32> {
    let t = id.rsplit_once("_TIME")?.1;
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u32>().ok().filter(|&t| t != 0)
}

pub fn prepare(app_id: &str) {
    if let Some(t) = std::env::var("DESKTOP_STARTUP_ID").ok().as_deref().and_then(parse_launch_time) {
        let _ = LAUNCH_TIME.set(t);
    }
    // WebKitGTK's DMA-BUF renderer shows a blank window on some GPU/driver
    // combinations (notably NVIDIA); the fallback is fine for Halo's UI.
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    let mode: &'static str = if crate::session() == crate::SessionKind::X11 {
        "x11"
    } else {
        // "compat" (Compatibility pill) or the older "xwayland" value.
        let setting = match pill_mode_setting(app_id).as_str() {
            "compat" | "xwayland" => "xwayland".to_string(),
            other => other.to_string(),
        };
        let has_x = std::env::var_os("DISPLAY").is_some();
        let forced_gdk = std::env::var("GDK_BACKEND").ok();
        if forced_gdk.as_deref() == Some("x11") {
            "xwayland"
        } else if setting == "xwayland" && has_x {
            std::env::set_var("GDK_BACKEND", "x11");
            "xwayland"
        } else if setting != "xwayland" && has_layer_shell() && layer_lib().is_some() {
            std::env::set_var("GDK_BACKEND", "wayland");
            "layer-shell"
        } else if has_x {
            // GNOME has no layer-shell; under XWayland the pill can stay on top
            // and sit where Halo puts it.
            std::env::set_var("GDK_BACKEND", "x11");
            "xwayland"
        } else {
            "window"
        }
    };
    let _ = MODE.set(mode);
}

fn has_layer_shell() -> bool {
    use wayland_client::protocol::wl_registry;
    use wayland_client::{Connection, Dispatch, QueueHandle};
    struct Globals(Vec<String>);
    impl Dispatch<wl_registry::WlRegistry, ()> for Globals {
        fn event(state: &mut Self, _: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
            if let wl_registry::Event::Global { interface, .. } = event {
                state.0.push(interface);
            }
        }
    }
    let Ok(conn) = Connection::connect_to_env() else { return false };
    let mut q = conn.new_event_queue();
    let qh = q.handle();
    let _reg = conn.display().get_registry(&qh, ());
    let mut g = Globals(vec![]);
    if q.roundtrip(&mut g).is_err() {
        return false;
    }
    g.0.iter().any(|i| i == "zwlr_layer_shell_v1")
}

// ------------------------------------------------------------------ gtk-layer-shell

struct LayerLib {
    _lib: libloading::Library,
    is_supported: unsafe extern "C" fn() -> i32,
    init: unsafe extern "C" fn(*mut c_void),
    set_layer: unsafe extern "C" fn(*mut c_void, i32),
    set_anchor: unsafe extern "C" fn(*mut c_void, i32, i32),
    set_exclusive_zone: unsafe extern "C" fn(*mut c_void, i32),
    set_namespace: unsafe extern "C" fn(*mut c_void, *const std::ffi::c_char),
    set_keyboard_mode: Option<unsafe extern "C" fn(*mut c_void, i32)>,
    set_keyboard_interactivity: Option<unsafe extern "C" fn(*mut c_void, i32)>,
    is_layer_window: unsafe extern "C" fn(*mut c_void) -> i32,
}

static LAYER: OnceLock<Option<LayerLib>> = OnceLock::new();

fn layer_lib() -> Option<&'static LayerLib> {
    LAYER
        .get_or_init(|| unsafe {
            let mut candidates: Vec<PathBuf> = vec![];
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    candidates.push(dir.join("../lib/libgtk-layer-shell.so.0"));
                    candidates.push(dir.join("../lib/x86_64-linux-gnu/libgtk-layer-shell.so.0"));
                }
            }
            candidates.push(PathBuf::from("libgtk-layer-shell.so.0"));
            let lib = candidates.iter().find_map(|p| libloading::Library::new(p).ok())?;
            macro_rules! sym {
                ($n:literal) => {
                    *lib.get($n).ok()?
                };
            }
            Some(LayerLib {
                is_supported: sym!(b"gtk_layer_is_supported\0"),
                init: sym!(b"gtk_layer_init_for_window\0"),
                set_layer: sym!(b"gtk_layer_set_layer\0"),
                set_anchor: sym!(b"gtk_layer_set_anchor\0"),
                set_exclusive_zone: sym!(b"gtk_layer_set_exclusive_zone\0"),
                set_namespace: sym!(b"gtk_layer_set_namespace\0"),
                set_keyboard_mode: lib.get(b"gtk_layer_set_keyboard_mode\0").ok().map(|s| *s),
                set_keyboard_interactivity: lib.get(b"gtk_layer_set_keyboard_interactivity\0").ok().map(|s| *s),
                is_layer_window: sym!(b"gtk_layer_is_layer_window\0"),
                _lib: lib,
            })
        })
        .as_ref()
}

/// Turn an unmapped, unrealized GtkWindow into a click-through overlay layer
/// surface covering the output's usable area. Returns false if it couldn't.
///
/// # Safety
/// `gtk_window` must be a valid `GtkWindow*`, not yet realized, on the GTK thread.
pub unsafe fn make_layer_overlay(gtk_window: *mut c_void) -> bool {
    let Some(l) = layer_lib() else { return false };
    if (l.is_supported)() == 0 {
        return false;
    }
    (l.init)(gtk_window);
    if (l.is_layer_window)(gtk_window) == 0 {
        return false;
    }
    const OVERLAY: i32 = 3;
    (l.set_layer)(gtk_window, OVERLAY);
    for edge in 0..4 {
        (l.set_anchor)(gtk_window, edge, 1);
    }
    // 0: stay inside panels' reserved areas (the work area), reserve nothing.
    (l.set_exclusive_zone)(gtk_window, 0);
    let ns = c"halo-pill";
    (l.set_namespace)(gtk_window, ns.as_ptr());
    if let Some(f) = l.set_keyboard_mode {
        f(gtk_window, 0);
    } else if let Some(f) = l.set_keyboard_interactivity {
        f(gtk_window, 0);
    }
    true
}

// ------------------------------------------------------------------ launcher entry

/// When running from an AppImage, add Halo to the app menu (and keep the entry
/// pointing at wherever the AppImage now lives).
pub fn install_launcher(app_id: &str, name: &str, comment: &str, icon_png: &[u8]) -> Result<(), String> {
    let Some(appimage) = std::env::var_os("APPIMAGE").map(PathBuf::from) else { return Ok(()) };
    let base = data_home();
    let icon_dir = base.join("icons/hicolor/256x256/apps");
    let apps = base.join("applications");
    std::fs::create_dir_all(&icon_dir).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&apps).map_err(|e| e.to_string())?;
    let icon = icon_dir.join(format!("{app_id}.png"));
    if std::fs::read(&icon).map(|b| b != icon_png).unwrap_or(true) {
        std::fs::write(&icon, icon_png).map_err(|e| e.to_string())?;
    }
    let entry = desktop_entry(&appimage, app_id, name, comment);
    let path = apps.join(format!("{app_id}.desktop"));
    if std::fs::read_to_string(&path).map(|s| s != entry).unwrap_or(true) {
        std::fs::write(&path, entry).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn quote_exec(p: &Path) -> String {
    let s = p.to_string_lossy();
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('`', "\\`").replace('$', "\\$"))
}

pub fn desktop_entry(appimage: &Path, app_id: &str, name: &str, comment: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName={name}\nComment={comment}\nExec={} %U\nTryExec={}\nIcon={app_id}\nTerminal=false\nCategories=Utility;Accessibility;\nKeywords=dictation;voice;speech;\nStartupWMClass={app_id}\nX-Halo-AppImage=1\n",
        quote_exec(appimage),
        appimage.to_string_lossy()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launcher_entry_quotes_paths() {
        let e = desktop_entry(Path::new("/home/daniel/Downloads/Halo 0.1.1.AppImage"), "app.halo.dictation", "Halo", "Dictation");
        assert!(e.contains("Exec=\"/home/daniel/Downloads/Halo 0.1.1.AppImage\" %U"));
        assert!(e.contains("Icon=app.halo.dictation"));
    }
}

#[cfg(test)]
mod launch_time_tests {
    use super::parse_launch_time;

    #[test]
    fn startup_id_timestamps() {
        assert_eq!(parse_launch_time("thunar-1234-host-halo-0_TIME5551234"), Some(5551234));
        assert_eq!(parse_launch_time("xfce4-panel/|usr|bin|halo/1234-5-host_TIME42"), Some(42));
        assert_eq!(parse_launch_time("_TIME0"), None);
        assert_eq!(parse_launch_time("no-time-here"), None);
    }
}
