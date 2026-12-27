//! Windows-only pieces of Halo. On other platforms every function is a
//! harmless stub so the app still builds (for development on macOS/Linux).

pub mod keys;

#[cfg(windows)]
mod clipboard;
#[cfg(windows)]
mod focus;
#[cfg(windows)]
mod hotkey;
#[cfg(windows)]
mod inject;

pub use halo_core::field::FocusInfo;

/// What the keyboard hook reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    Down,
    Up,
    /// Escape while dictating.
    Cancel,
    /// A new hotkey was captured in "press a key" mode.
    Captured { vk: u32, mods: u8 },
    /// Esc while recording a new hotkey: recording stopped, key unchanged.
    CaptureCancelled,
    /// The desktop changed the shortcut itself (Linux portal); re-read its label.
    Relabel,
}

pub const MOD_CTRL: u8 = 1;
pub const MOD_SHIFT: u8 = 2;
pub const MOD_ALT: u8 = 4;
pub const MOD_WIN: u8 = 8;

/// Marker put in dwExtraInfo of every key Halo injects, so the hook ignores them.
pub const INJECT_MAGIC: usize = 0x4841_4C4F; // "HALO"

#[cfg(windows)]
pub use hotkey::{is_active, is_capturing, set_active, set_capture, set_hotkey, set_suppress, start_hook};
#[cfg(windows)]
pub use focus::{focus_info, foreground_window};
#[cfg(windows)]
pub use inject::{copy_text, insert_text, paste_text, paste_text_fast, type_text, type_text_fast, wait_modifiers_released};

#[cfg(not(windows))]
mod stubs {
    use super::*;
    pub fn start_hook(_cb: Box<dyn Fn(HotkeyEvent) + Send + Sync>) -> Result<(), String> {
        Err("The global hold-to-talk key is only available on Windows".into())
    }
    pub fn set_hotkey(_vk: u32, _mods: u8) {}
    pub fn set_active(_on: bool) {}
    pub fn set_capture(_on: bool) {}
    pub fn is_capturing() -> bool {
        false
    }
    pub fn set_suppress(_on: bool) {}
    pub fn is_active() -> bool {
        false
    }
    pub fn focus_info() -> FocusInfo {
        FocusInfo::default()
    }
    pub fn foreground_window() -> isize {
        0
    }
    pub fn type_text(_t: &str, _soft_newlines: bool) -> Result<(), String> {
        Err("Typing is only available on Windows".into())
    }
    pub fn paste_text(_t: &str, _restore: bool) -> Result<(), String> {
        Err("Pasting is only available on Windows".into())
    }
    pub fn copy_text(_t: &str) -> Result<(), String> {
        Err("Clipboard is only available on Windows".into())
    }
    pub fn type_text_fast(_t: &str, _soft_newlines: bool) -> Result<(), String> {
        Err("Typing is only available on Windows".into())
    }
    pub fn paste_text_fast(_t: &str, _restore: bool) -> Result<(), String> {
        Err("Pasting is only available on Windows".into())
    }
    pub fn insert_text(_t: &str, _target: &halo_core::field::Target, _restore: bool) -> (Result<(), String>, &'static str) {
        (Err("Inserting is only available on Windows".into()), "clipboard")
    }
    pub fn wait_modifiers_released(_ms: u64) {}
}
#[cfg(not(windows))]
pub use stubs::*;
