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

/// What `install_launcher` did (logged by the caller, and kept in
/// launcher.log in the data folder so a missing menu entry can be diagnosed).
#[derive(Debug, Clone, PartialEq)]
pub enum Launcher {
    /// Not running from an AppImage (dev build, extracted copy): nothing to do.
    NotAppImage,
    /// Our entry is in place (written now, or already up to date).
    Written { path: PathBuf, changed: bool },
    /// Another tool (Gear Lever, AppImageLauncher, the user) already has a
    /// menu entry for this AppImage or for Halo; ours was not written (and an
    /// older one of ours was removed so Halo isn't listed twice).
    Managed { by: PathBuf },
}

/// When running from an AppImage, add Halo to the app menu (and keep the entry
/// pointing at wherever the AppImage now lives).
///
/// v0.1.9 (Daniel, Manjaro XFCE: "halo" not found in the app menu search):
/// - no TryExec: a menu hides an entry whose TryExec isn't an executable
///   file, which is what happens when the AppImage was moved, renamed or
///   lost its executable bit since the last launch;
/// - icon by absolute path (no icon-theme cache needed);
/// - written atomically (temp file + rename in the same folder), so the
///   menu's file monitor sees one complete new file, then the folder's
///   mtime is bumped and update-desktop-database / xdg-desktop-menu are
///   asked to refresh (best effort, if installed);
/// - every step's error is returned instead of skipped;
/// - an entry made by Gear Lever (or AppImageLauncher, or by hand) for this
///   AppImage or for Halo is respected: no second entry.
pub fn install_launcher(app_id: &str, name: &str, comment: &str, icon_png: &[u8]) -> Result<Launcher, String> {
    let Some(appimage) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_absolute()) else { return Ok(Launcher::NotAppImage) };
    install_launcher_in(&data_home(), &appimage, app_id, name, comment, icon_png)
}

pub fn install_launcher_in(base: &Path, appimage: &Path, app_id: &str, name: &str, comment: &str, icon_png: &[u8]) -> Result<Launcher, String> {
    let icon_dir = base.join("icons/hicolor/256x256/apps");
    let apps = base.join("applications");
    std::fs::create_dir_all(&apps).map_err(|e| format!("create {}: {e}", apps.display()))?;
    let path = apps.join(format!("{app_id}.desktop"));

    if let Some(other) = managed_elsewhere(&apps, &path, appimage, app_id, name) {
        // Ours too would list Halo twice: take ours away if we made one.
        if std::fs::read_to_string(&path).map(|s| s.contains(MARK)).unwrap_or(false) {
            std::fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
            refresh_menu(&apps);
        }
        return Ok(Launcher::Managed { by: other });
    }

    std::fs::create_dir_all(&icon_dir).map_err(|e| format!("create {}: {e}", icon_dir.display()))?;
    let icon = icon_dir.join(format!("{app_id}.png"));
    if std::fs::read(&icon).map(|b| b != icon_png).unwrap_or(true) {
        write_atomic(&icon, icon_png)?;
    }
    let entry = desktop_entry(appimage, app_id, name, comment, &icon);
    let changed = std::fs::read_to_string(&path).map(|s| s != entry).unwrap_or(true);
    if changed {
        write_atomic(&path, entry.as_bytes())?;
        refresh_menu(&apps);
    }
    Ok(Launcher::Written { path, changed })
}

/// Marks entries Halo wrote itself.
const MARK: &str = "X-Halo-AppImage=1";

/// A .desktop file in `apps` (other than one Halo wrote) that already
/// launches this AppImage or Halo: Gear Lever's (`gearlever_*.desktop`, or
/// any entry mentioning gearlever), AppImageLauncher's (`appimagekit_*`),
/// one with the same Exec path, or one at our own file name that Halo
/// didn't write (Gear Lever can keep the AppImage's desktop file name).
fn managed_elsewhere(apps: &Path, ours: &Path, appimage: &Path, app_id: &str, name: &str) -> Option<PathBuf> {
    let me = std::fs::canonicalize(appimage).unwrap_or_else(|_| appimage.to_path_buf());
    let me_s = me.to_string_lossy().to_string();
    let raw_s = appimage.to_string_lossy().to_string();
    let rd = std::fs::read_dir(apps).ok()?;
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("desktop") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        if p == ours && text.contains(MARK) {
            continue;
        }
        if text.contains(MARK) {
            continue; // an older Halo entry under another name; harmless
        }
        let fname = p.file_name().and_then(|f| f.to_str()).unwrap_or("").to_ascii_lowercase();
        let low = text.to_ascii_lowercase();
        let entry_name = text.lines().find_map(|l| l.strip_prefix("Name=")).unwrap_or("").trim().to_string();
        let names_halo = entry_name.eq_ignore_ascii_case(name) || low.contains(&app_id.to_ascii_lowercase());
        let execs: Vec<String> = text
            .lines()
            .filter_map(|l| l.strip_prefix("Exec=").or_else(|| l.strip_prefix("TryExec=")))
            .map(|v| exec_path(v))
            .collect();
        let same_file = execs.iter().any(|x| {
            if x == &raw_s || x == &me_s {
                return true;
            }
            std::fs::canonicalize(x).map(|c| c == me).unwrap_or(false)
        });
        let tool = fname.starts_with("gearlever_") || low.contains("gearlever") || fname.starts_with("appimagekit_") || low.contains("x-appimage-");
        if same_file || (p == ours) || (tool && names_halo) {
            return Some(p);
        }
    }
    None
}

/// The program path of an Exec= / TryExec= value (first word, quotes undone).
fn exec_path(v: &str) -> String {
    let v = v.trim();
    if let Some(rest) = v.strip_prefix('"') {
        let mut out = String::new();
        let mut it = rest.chars();
        while let Some(c) = it.next() {
            match c {
                '\\' => {
                    if let Some(n) = it.next() {
                        out.push(n)
                    }
                }
                '"' => break,
                c => out.push(c),
            }
        }
        out
    } else {
        // Unquoted: a desktop launcher (env VAR=1 prog ...) or the program itself.
        let words: Vec<&str> = v.split_whitespace().collect();
        let mut i = 0;
        if words.first() == Some(&"env") {
            i = 1;
            while i < words.len() && words[i].contains('=') {
                i += 1;
            }
        }
        words.get(i).map(|s| s.to_string()).unwrap_or_default()
    }
}

/// Write via a temp file in the same folder and rename over the target.
fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let dir = path.parent().ok_or("no parent folder")?;
    let tmp = dir.join(format!(".{}.tmp-{}", path.file_name().and_then(|f| f.to_str()).unwrap_or("halo"), std::process::id()));
    let r = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))?;
        }
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = r {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {e}", path.display()));
    }
    Ok(())
}

/// Nudge the menus: bump the folder's mtime (garcon/KDE watch it) and run
/// the freedesktop refresh tools when present. Best effort, never waits.
fn refresh_menu(apps: &Path) {
    let now = std::time::SystemTime::now();
    if let Ok(f) = std::fs::File::open(apps) {
        let _ = f.set_modified(now);
    }
    for (cmd, args) in [("update-desktop-database", vec!["-q".to_string(), apps.to_string_lossy().to_string()]), ("xdg-desktop-menu", vec!["forceupdate".to_string()])] {
        let _ = std::process::Command::new(cmd)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|mut c| {
                std::thread::spawn(move || {
                    let _ = c.wait();
                })
            });
    }
}

fn quote_exec(p: &Path) -> String {
    let s = p.to_string_lossy();
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('`', "\\`").replace('$', "\\$"))
}

pub fn desktop_entry(appimage: &Path, app_id: &str, name: &str, comment: &str, icon: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nVersion=1.0\nName={name}\nGenericName=Dictation\nComment={comment}\nExec={} %U\nIcon={}\nTerminal=false\nCategories=Utility;Accessibility;\nKeywords=halo;dictation;voice;speech;\nStartupWMClass={app_id}\nStartupNotify=true\n{MARK}\n",
        quote_exec(appimage),
        icon.to_string_lossy()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("halo-launcher-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn launcher_entry_quotes_paths() {
        let e = desktop_entry(Path::new("/home/daniel/Downloads/Halo 0.1.1.AppImage"), "app.halo.dictation", "Halo", "Dictation", Path::new("/i/app.halo.dictation.png"));
        assert!(e.contains("Exec=\"/home/daniel/Downloads/Halo 0.1.1.AppImage\" %U"));
        assert!(e.contains("Icon=/i/app.halo.dictation.png"));
        assert!(!e.contains("TryExec"), "a stale TryExec hides the entry");
        assert!(e.contains("Name=Halo\n") && e.contains("Categories=Utility;"));
        assert_eq!(exec_path("\"/home/daniel/Downloads/Halo 0.1.1.AppImage\" %U"), "/home/daniel/Downloads/Halo 0.1.1.AppImage");
        assert_eq!(exec_path("env DESKTOPINTEGRATION=1 /home/d/AppImages/halo.appimage %U"), "/home/d/AppImages/halo.appimage");
    }

    #[test]
    fn writes_then_respects_gear_lever() {
        let base = tmp("gl");
        let img = base.join("AppImages/halo.appimage");
        std::fs::create_dir_all(img.parent().unwrap()).unwrap();
        std::fs::write(&img, b"x").unwrap();
        // Plain AppImage: our entry is written, and a second launch changes nothing.
        let r = install_launcher_in(&base, &img, "app.halo.dictation", "Halo", "c", b"png").unwrap();
        let ours = base.join("applications/app.halo.dictation.desktop");
        assert_eq!(r, Launcher::Written { path: ours.clone(), changed: true });
        assert!(std::fs::read_to_string(&ours).unwrap().contains(MARK));
        let r = install_launcher_in(&base, &img, "app.halo.dictation", "Halo", "c", b"png").unwrap();
        assert_eq!(r, Launcher::Written { path: ours.clone(), changed: false });
        // Gear Lever integrates it: ours goes away, theirs is left alone.
        let gl = base.join("applications/halo.desktop");
        std::fs::write(&gl, format!("[Desktop Entry]\nName=Halo\nExec={} %U\nX-AppImage-Version=0.1.9\n", img.display())).unwrap();
        let r = install_launcher_in(&base, &img, "app.halo.dictation", "Halo", "c", b"png").unwrap();
        assert_eq!(r, Launcher::Managed { by: gl.clone() });
        assert!(!ours.exists());
        assert!(gl.exists());
        // Gear Lever's own file at our file name: never overwritten.
        std::fs::remove_file(&gl).unwrap();
        let theirs = "[Desktop Entry]\nName=Halo\nExec=/somewhere/else.appimage\n";
        std::fs::write(&ours, theirs).unwrap();
        let r = install_launcher_in(&base, &img, "app.halo.dictation", "Halo", "c", b"png").unwrap();
        assert!(matches!(r, Launcher::Managed { .. }));
        assert_eq!(std::fs::read_to_string(&ours).unwrap(), theirs);
        // gearlever_ prefixed entry for Halo (older Gear Lever), different path.
        std::fs::remove_file(&ours).unwrap();
        std::fs::write(base.join("applications/gearlever_halo_1a2b3c.desktop"), "[Desktop Entry]\nName=Halo\nExec=/x/gearlever_halo_1a2b3c.appimage\n").unwrap();
        let r = install_launcher_in(&base, &img, "app.halo.dictation", "Halo", "c", b"png").unwrap();
        assert!(matches!(r, Launcher::Managed { .. }));
        // Some unrelated Gear Lever app does not stop us.
        std::fs::remove_file(base.join("applications/gearlever_halo_1a2b3c.desktop")).unwrap();
        std::fs::write(base.join("applications/gearlever_other_9.desktop"), "[Desktop Entry]\nName=Other\nExec=/x/other.appimage\n").unwrap();
        let r = install_launcher_in(&base, &img, "app.halo.dictation", "Halo", "c", b"png").unwrap();
        assert!(matches!(r, Launcher::Written { changed: true, .. }));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn moved_appimage_rewrites_exec() {
        let base = tmp("mv");
        let a = base.join("Downloads/Halo_0.1.8_amd64.AppImage");
        let b = base.join("Apps/Halo_0.1.9_amd64.AppImage");
        for p in [&a, &b] {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        install_launcher_in(&base, &a, "app.halo.dictation", "Halo", "c", b"png").unwrap();
        let r = install_launcher_in(&base, &b, "app.halo.dictation", "Halo", "c", b"png").unwrap();
        assert!(matches!(r, Launcher::Written { changed: true, .. }));
        let s = std::fs::read_to_string(base.join("applications/app.halo.dictation.desktop")).unwrap();
        assert!(s.contains(&b.to_string_lossy().to_string()) && !s.contains("Downloads"));
        let _ = std::fs::remove_dir_all(&base);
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
