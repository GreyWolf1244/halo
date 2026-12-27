//! One surface over the OS layers: `halo-win` on Windows, `halo-linux` on Linux.

#[cfg(not(target_os = "linux"))]
pub use halo_win::{copy_text, focus_info, insert_text, is_capturing, paste_text, set_active, set_capture, set_hotkey, start_hook, type_text, wait_modifiers_released};

#[cfg(target_os = "linux")]
pub use halo_linux::{copy_text, focus_info, insert_text, is_capturing, paste_text, set_active, set_capture, set_hotkey, start_hook, type_text, wait_modifiers_released};

pub use halo_win::HotkeyEvent;

/// v0.2.2: the focused field looked up on a long-lived thread, so the
/// insert stage doesn't pay for it: `focus_soon()` at key release (it runs
/// beside the speech model), `.recv()` when the text is ready. One thread
/// keeps Windows' UI Automation object (and AT-SPI's state) warm.
pub fn focus_soon() -> std::sync::mpsc::Receiver<halo_core::field::FocusInfo> {
    use std::sync::mpsc::{channel, Sender};
    use std::sync::{Mutex, OnceLock};
    static Q: OnceLock<Mutex<Sender<Sender<halo_core::field::FocusInfo>>>> = OnceLock::new();
    let (tx, rx) = channel();
    let q = Q.get_or_init(|| {
        let (qtx, qrx) = channel::<Sender<halo_core::field::FocusInfo>>();
        let _ = std::thread::Builder::new().name("halo-focus-lookup".into()).spawn(move || {
            for reply in qrx {
                let _ = reply.send(focus_info());
            }
        });
        Mutex::new(qtx)
    });
    if q.lock().unwrap().send(tx.clone()).is_err() {
        let _ = tx.send(focus_info());
    }
    rx
}

/// A dictation is listening (Esc cancels it).
pub fn is_listening() -> bool {
    #[cfg(windows)]
    {
        halo_win::is_active()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Halo's own page forwards the dictation key to the backend while Halo's
/// window is focused (Windows doesn't run the low-level keyboard hook while
/// Halo's own window is in front; see halo-win hotkey.rs). Linux's X11 grab
/// and the Wayland portal see the key with Halo focused.
pub const PAGE_KEYS: bool = cfg!(windows);

/// Call before Tauri starts (Linux picks the GTK backend for the pill here).
pub fn prepare() {
    #[cfg(target_os = "linux")]
    halo_linux::desktop::prepare(halo_linux::APP_ID);
}

/// Once the data folder is known, before `start_hook`.
pub fn init(_data_dir: &std::path::Path) {
    #[cfg(target_os = "linux")]
    {
        halo_linux::set_data_dir(_data_dir.to_path_buf());
        // App-menu entry (v0.1.9: every outcome logged, and kept in
        // launcher.log in the data folder for diagnosing a missing entry).
        let r = halo_linux::desktop::install_launcher(
            halo_linux::APP_ID,
            "Halo",
            "Hold a key, talk, and polished text appears where you type",
            include_bytes!("../icons/128x128@2x.png"),
        );
        let line = format!(
            "{} APPIMAGE={:?} XDG_DATA_HOME={:?} -> {:?}\n",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
            std::env::var_os("APPIMAGE"),
            std::env::var_os("XDG_DATA_HOME"),
            r
        );
        eprint!("[halo] launcher entry: {line}");
        let _ = std::fs::write(_data_dir.join("launcher.log"), line);
    }
}

/// Label for the dictation key when the OS owns it (Wayland portal shortcut).
pub fn hotkey_label_override() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        halo_linux::hotkey_label_override()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Current problem with the dictation key, if any (refreshes on Linux).
pub fn hotkey_error() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        halo_linux::hotkey_error()
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Platform details for the UI.
pub fn info() -> serde_json::Value {
    #[cfg(target_os = "linux")]
    {
        serde_json::to_value(halo_linux::status()).unwrap_or_default()
    }
    #[cfg(not(target_os = "linux"))]
    {
        serde_json::json!({ "session": "windows", "hotkey_backend": "hook", "can_capture": true, "input_backend": "sendinput", "input_ready": true, "releases_work": true, "overlay_mode": "windows" })
    }
}

pub fn configure_shortcut() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        halo_linux::configure_shortcut()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("Press Change and then the key you want".into())
    }
}

pub fn request_input_permission() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        halo_linux::request_input_permission()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(())
    }
}
