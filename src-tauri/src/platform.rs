//! One surface over the OS layers: `halo-win` on Windows, `halo-linux` on Linux.

#[cfg(not(target_os = "linux"))]
pub use halo_win::{copy_text, focus_info, is_capturing, paste_text, set_active, set_capture, set_hotkey, start_hook, type_text, wait_modifiers_released};

#[cfg(target_os = "linux")]
pub use halo_linux::{copy_text, focus_info, is_capturing, paste_text, set_active, set_capture, set_hotkey, start_hook, type_text, wait_modifiers_released};

pub use halo_win::HotkeyEvent;

/// Halo's own window has the keyboard. Windows: put the low-level keyboard
/// hook back at the front of the hook chain (see halo_win::rehook).
pub fn rehook() {
    #[cfg(windows)]
    halo_win::rehook();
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
/// window is focused (Windows: the hook can't be relied on there). Linux's
/// X11 grab and the Wayland portal see the key with Halo focused.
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
        if let Err(e) = halo_linux::desktop::install_launcher(
            halo_linux::APP_ID,
            "Halo",
            "Hold a key, talk, and polished text appears where you type",
            include_bytes!("../icons/128x128@2x.png"),
        ) {
            eprintln!("[halo] launcher entry: {e}");
        }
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
