//! Linux pieces of Halo, with the same surface as `halo-win` so the app can
//! call either one. Detected at runtime:
//!
//! | | X11 | Wayland |
//! |---|---|---|
//! | Dictation key | passive key grab (XGrabKey) | GlobalShortcuts portal (system dialog) |
//! | Typing | XTest | RemoteDesktop portal (system dialog, asked once) presses Ctrl+V |
//! | Clipboard | X11 selection | wlr/ext data-control, else XWayland |
//! | Focused field | AT-SPI + EWMH active window | AT-SPI |
//!
//! Nothing here needs root, udev rules, uinput, group changes or a terminal.

pub mod keymap;
pub mod shape;

#[cfg(target_os = "linux")]
mod atspi;
#[cfg(target_os = "linux")]
mod clip;
#[cfg(target_os = "linux")]
pub mod desktop;
#[cfg(target_os = "linux")]
mod portal;
#[cfg(target_os = "linux")]
mod x11;

pub use halo_core::field::FocusInfo;
pub use halo_win::{HotkeyEvent, MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_WIN};

#[cfg(target_os = "linux")]
pub use imp::*;
#[cfg(target_os = "linux")]
pub use x11::Pointer;

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use serde::Serialize;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::Duration;

    pub const APP_ID: &str = "app.halo.dictation";

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
    #[serde(rename_all = "lowercase")]
    pub enum SessionKind {
        X11,
        Wayland,
    }

    pub fn session() -> SessionKind {
        let ty = std::env::var("XDG_SESSION_TYPE").unwrap_or_default().to_lowercase();
        if ty == "wayland" || (ty != "x11" && std::env::var_os("WAYLAND_DISPLAY").is_some()) {
            SessionKind::Wayland
        } else {
            SessionKind::X11
        }
    }

    pub fn desktop_name() -> String {
        std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()
    }

    static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
    static STARTED: AtomicBool = AtomicBool::new(false);
    /// The focused element looked like a terminal: paste with Ctrl+Shift+V.
    static LAST_TERMINAL: AtomicBool = AtomicBool::new(false);
    static LAST_FOCUS: Mutex<Option<FocusInfo>> = Mutex::new(None);

    /// Where the portal restore token lives. Call before `start_hook`.
    pub fn set_data_dir(dir: PathBuf) {
        let _ = DATA_DIR.set(dir);
    }

    fn data_dir() -> PathBuf {
        DATA_DIR.get().cloned().unwrap_or_else(|| std::env::temp_dir().join("halo"))
    }

    /// Start the dictation key listener (and, on Wayland, ask for the shortcut
    /// and typing permission through the desktop's own dialogs).
    pub fn start_hook(cb: Box<dyn Fn(HotkeyEvent) + Send + Sync>) -> Result<(), String> {
        if STARTED.swap(true, Ordering::SeqCst) {
            return Err("Hook already started".into());
        }
        atspi::start();
        match session() {
            SessionKind::Wayland => portal::start(APP_ID, data_dir(), cb),
            SessionKind::X11 => x11::start(cb),
        }
    }

    pub fn set_hotkey(vk: u32, mods: u8) {
        // On Wayland the desktop owns the shortcut; pausing is handled by the app.
        x11::set_hotkey(vk, mods);
    }
    pub fn set_active(on: bool) {
        if session() == SessionKind::X11 {
            x11::set_active(on);
        }
    }
    pub fn set_capture(on: bool) {
        if session() == SessionKind::X11 {
            x11::set_capture(on);
        }
    }
    pub fn set_suppress(_on: bool) {}
    pub fn is_capturing() -> bool {
        session() == SessionKind::X11 && x11::is_capturing()
    }

    /// Window focus helpers for X11 (and XWayland) windows; see x11.rs.
    pub fn make_unfocusable(xid: u32) -> Result<(), String> {
        x11::make_unfocusable(xid)
    }
    pub fn activate_window(xid: u32, time: u32, pager: bool) -> Result<(), String> {
        x11::activate_window(xid, time, pager)
    }
    pub fn input_focus() -> u32 {
        x11::input_focus()
    }

    #[derive(Debug, Clone, Serialize)]
    pub struct Status {
        pub session: SessionKind,
        pub desktop: String,
        /// "x11-grab" | "portal"
        pub hotkey_backend: &'static str,
        /// The key label to show when the desktop owns it (Wayland).
        pub hotkey_label: Option<String>,
        pub hotkey_error: Option<String>,
        /// Halo can record a new key itself (X11). On Wayland the desktop's dialog does it.
        pub can_capture: bool,
        pub can_configure: bool,
        /// Wayland: whether the desktop reports key release (true hold-to-talk).
        pub releases_work: bool,
        /// "xtest" | "portal"
        pub input_backend: &'static str,
        pub input_ready: bool,
        pub input_error: Option<String>,
        pub atspi_error: Option<String>,
        /// "layer-shell" | "xwayland" | "x11" | "window"
        pub overlay_mode: String,
    }

    pub fn status() -> Status {
        let s = session();
        let wl = s == SessionKind::Wayland;
        Status {
            session: s,
            desktop: desktop_name(),
            hotkey_backend: if wl { "portal" } else { "x11-grab" },
            hotkey_label: if wl { portal::label() } else { None },
            hotkey_error: if wl { portal::hotkey_error() } else { x11::grab_error() },
            can_capture: !wl,
            can_configure: wl && portal::can_configure(),
            releases_work: !wl || portal::releases_work(),
            input_backend: if wl { "portal" } else { "xtest" },
            input_ready: !wl || portal::input_ready(),
            input_error: if wl { portal::input_error() } else { None },
            atspi_error: atspi::status(),
            overlay_mode: desktop::overlay_mode().to_string(),
        }
    }

    pub fn hotkey_label_override() -> Option<String> {
        if session() == SessionKind::Wayland {
            Some(portal::label().unwrap_or_else(|| if portal::shortcuts_ready() { "Not set".into() } else { "Setting up…".into() }))
        } else {
            None
        }
    }

    pub fn hotkey_error() -> Option<String> {
        match session() {
            SessionKind::Wayland => portal::hotkey_error(),
            SessionKind::X11 => x11::grab_error(),
        }
    }

    /// Wayland: open the desktop's shortcut settings for Halo.
    pub fn configure_shortcut() -> Result<(), String> {
        portal::configure()
    }

    /// Wayland: ask again for permission to press keys.
    pub fn request_input_permission() -> Result<(), String> {
        if session() == SessionKind::Wayland {
            portal::request_input()
        } else {
            Ok(())
        }
    }

    pub(crate) fn process_name(pid: u32) -> String {
        let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        let name = exe.filter(|n| !n.is_empty()).or_else(|| std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim().to_string())).unwrap_or_default();
        // "firefox (deleted)" after an update
        name.trim_end_matches(" (deleted)").to_lowercase()
    }

    /// What has focus right now, as UI Automation-shaped info.
    pub fn focus_info() -> FocusInfo {
        let mut info = match atspi::focused() {
            Some(a) if a.has(halo_core::field::atspi_state::FOCUSED) => halo_core::field::from_atspi(&a),
            _ => FocusInfo::default(),
        };
        if session() == SessionKind::X11 {
            if let Some(w) = x11::active_window() {
                let exe = w.pid.map(process_name).unwrap_or_default();
                if !info.has_element || (!exe.is_empty() && info.exe != exe) {
                    // AT-SPI is stale or silent for this app: go by the window.
                    info = FocusInfo { exe, window_title: w.title, window_class: w.class, ..Default::default() };
                } else if info.window_title.is_empty() {
                    info.window_title = w.title;
                }
            }
        }
        if info.exe.is_empty() {
            // Unknown app (no accessibility info): still try to insert.
            info.exe = "unknown".into();
        }
        let terminal = halo_core::field::classify(&info, false).kind == halo_core::field::FieldKind::Terminal;
        LAST_TERMINAL.store(terminal, Ordering::SeqCst);
        *LAST_FOCUS.lock().unwrap() = Some(info.clone());
        info
    }

    /// Raw AT-SPI view of the focused element (diagnostics).
    pub fn atspi_focused() -> Option<halo_core::field::AtspiFocus> {
        atspi::focused()
    }

    pub fn foreground_window() -> isize {
        if session() == SessionKind::X11 {
            x11::active_window().map(|w| w.id as isize).unwrap_or(0)
        } else {
            0
        }
    }

    /// Type text keystroke by keystroke. X11 only: on Wayland this returns an
    /// error so the caller pastes instead (portal keysyms depend on the layout).
    pub fn type_text(text: &str, soft_newlines: bool) -> Result<(), String> {
        match session() {
            SessionKind::X11 => x11::type_text(text, soft_newlines),
            SessionKind::Wayland => Err("Typing goes through paste on Wayland".into()),
        }
    }

    /// Put text on the clipboard, press Ctrl+V (Ctrl+Shift+V in terminals),
    /// then put the old clipboard back.
    pub fn paste_text(text: &str, restore: bool) -> Result<(), String> {
        let saved = if restore { clip::get() } else { None };
        clip::set(text, true)?;
        std::thread::sleep(Duration::from_millis(60));
        let terminal = LAST_TERMINAL.load(Ordering::SeqCst);
        let r = match session() {
            SessionKind::X11 => x11::paste_keys(terminal),
            SessionKind::Wayland => portal::paste_keys(terminal),
        };
        if let Err(e) = r {
            // The text stays on the clipboard so the user can paste it.
            return Err(if session() == SessionKind::Wayland { format!("Copied — press Ctrl+V ({e})") } else { e });
        }
        if let Some(old) = saved {
            std::thread::spawn(move || {
                // Apps fetch the clipboard asynchronously; give them time.
                std::thread::sleep(Duration::from_millis(700));
                let _ = clip::set(&old, false);
            });
        }
        Ok(())
    }

    /// v0.2.2 typing: the keys go out without a wait per character.
    pub fn type_text_fast(text: &str, soft_newlines: bool) -> Result<(), String> {
        match session() {
            SessionKind::X11 => x11::type_text_fast(text, soft_newlines),
            SessionKind::Wayland => Err("Typing goes through paste on Wayland".into()),
        }
    }

    /// v0.2.2 paste: Ctrl+V right after the clipboard is ours (15 ms instead
    /// of 60) and no pauses inside the chord. The old clipboard still comes
    /// back 0.7 s later, on a thread, so the text is in before that.
    pub fn paste_text_fast(text: &str, restore: bool) -> Result<(), String> {
        let saved = if restore { clip::get() } else { None };
        clip::set(text, true)?;
        std::thread::sleep(Duration::from_millis(15));
        let terminal = LAST_TERMINAL.load(Ordering::SeqCst);
        let r = match session() {
            SessionKind::X11 => x11::paste_keys_with(terminal, false),
            SessionKind::Wayland => portal::paste_keys(terminal),
        };
        if let Err(e) = r {
            return Err(if session() == SessionKind::Wayland { format!("Copied — press Ctrl+V ({e})") } else { e });
        }
        if let Some(old) = saved {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(700));
                let _ = clip::set(&old, false);
            });
        }
        Ok(())
    }

    /// v0.2.2 insert: the way `halo_core::field::insert_plan` picks for this
    /// field and text (fast typing, else paste; typing falls back to paste).
    /// Returns what was done ("typed" / "pasted").
    pub fn insert_text(text: &str, target: &halo_core::field::Target, restore: bool) -> (Result<(), String>, &'static str) {
        use halo_core::field::InsertMethod;
        match halo_core::field::insert_plan(target, text.chars().count()) {
            InsertMethod::Type => match type_text_fast(text, target.soft_newlines) {
                Ok(()) => (Ok(()), "typed"),
                Err(_) => (paste_text_fast(text, restore), "pasted"),
            },
            InsertMethod::Paste => (paste_text_fast(text, restore), "pasted"),
            InsertMethod::Clipboard => (copy_text(text), "clipboard"),
        }
    }

    pub fn copy_text(text: &str) -> Result<(), String> {
        clip::set(text, false)
    }

    pub fn wait_modifiers_released(max_ms: u64) {
        match session() {
            SessionKind::X11 => x11::wait_modifiers_released(max_ms),
            // No way to read the keyboard on Wayland; the shortcut was just
            // released, give fingers a moment to leave Ctrl/Alt.
            SessionKind::Wayland => std::thread::sleep(Duration::from_millis(max_ms.min(250))),
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn compiled_for_other_os() {}
