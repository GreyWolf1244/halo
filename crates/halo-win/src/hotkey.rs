//! Global hold-to-talk key through a low-level keyboard hook (WH_KEYBOARD_LL).
//!
//! RegisterHotKey can't see a bare modifier like Right Alt, and can't report
//! key-up, so Halo watches the keyboard itself. The hook runs on its own
//! thread with a message loop and only forwards events through a callback;
//! the configured key is swallowed so Right Alt never opens app menus.

use crate::keys::is_modifier;
use crate::{HotkeyEvent, INJECT_MAGIC, MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_WIN};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::OnceLock;
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN,
    WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

type Callback = Box<dyn Fn(HotkeyEvent) + Send + Sync>;

static CALLBACK: OnceLock<Callback> = OnceLock::new();
static HOT_VK: AtomicU32 = AtomicU32::new(crate::keys::VK_RMENU);
static HOT_MODS: AtomicU8 = AtomicU8::new(0);
/// Modifier bits currently held (tracked from the hook itself).
static HELD: AtomicU8 = AtomicU8::new(0);
static IS_DOWN: AtomicBool = AtomicBool::new(false);
/// Dictation in progress: Escape cancels.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static SUPPRESS: AtomicBool = AtomicBool::new(true);
static CAPTURE: AtomicBool = AtomicBool::new(false);
/// Modifier pressed while capturing; captured alone if released with nothing else pressed.
static CAPTURE_PENDING: AtomicU32 = AtomicU32::new(0);
static CAPTURE_SWALLOW_UP: AtomicU32 = AtomicU32::new(0);

const VK_ESCAPE: u32 = 0x1B;

pub fn set_hotkey(vk: u32, mods: u8) {
    HOT_VK.store(vk, Ordering::SeqCst);
    HOT_MODS.store(mods, Ordering::SeqCst);
    IS_DOWN.store(false, Ordering::SeqCst);
}

pub fn set_active(on: bool) {
    ACTIVE.store(on, Ordering::SeqCst);
}

pub fn set_suppress(on: bool) {
    SUPPRESS.store(on, Ordering::SeqCst);
}

/// Next key pressed is reported as `Captured` (and swallowed) instead of acting as the hotkey.
pub fn set_capture(on: bool) {
    CAPTURE_PENDING.store(0, Ordering::SeqCst);
    CAPTURE.store(on, Ordering::SeqCst);
}

fn mod_bit(vk: u32) -> u8 {
    match vk {
        0x11 | 0xA2 | 0xA3 => MOD_CTRL,
        0x10 | 0xA0 | 0xA1 => MOD_SHIFT,
        0x12 | 0xA4 | 0xA5 => MOD_ALT,
        0x5B | 0x5C => MOD_WIN,
        _ => 0,
    }
}

fn emit(e: HotkeyEvent) {
    if let Some(cb) = CALLBACK.get() {
        cb(e);
    }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if kb.dwExtraInfo != INJECT_MAGIC {
            let msg = wparam.0 as u32;
            let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
            let vk = kb.vkCode;
            if handle(vk, down, up) {
                return LRESULT(1);
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// Returns true when the key should be swallowed.
fn handle(vk: u32, down: bool, up: bool) -> bool {
    // Track modifiers ourselves (GetAsyncKeyState lags inside LL hooks).
    let bit = mod_bit(vk);
    let mods_before = HELD.load(Ordering::SeqCst);
    if bit != 0 {
        if down {
            HELD.fetch_or(bit, Ordering::SeqCst);
        } else if up {
            HELD.fetch_and(!bit, Ordering::SeqCst);
        }
    }

    if CAPTURE.load(Ordering::SeqCst) {
        if down {
            if is_modifier(vk) {
                if CAPTURE_PENDING.load(Ordering::SeqCst) == 0 {
                    CAPTURE_PENDING.store(vk, Ordering::SeqCst);
                }
            } else {
                CAPTURE.store(false, Ordering::SeqCst);
                CAPTURE_SWALLOW_UP.store(vk, Ordering::SeqCst);
                emit(HotkeyEvent::Captured { vk, mods: mods_before });
            }
            return true;
        }
        if up {
            let pending = CAPTURE_PENDING.load(Ordering::SeqCst);
            if pending == vk {
                CAPTURE.store(false, Ordering::SeqCst);
                CAPTURE_PENDING.store(0, Ordering::SeqCst);
                emit(HotkeyEvent::Captured { vk, mods: 0 });
                return true;
            }
            return false;
        }
    }
    if up && CAPTURE_SWALLOW_UP.load(Ordering::SeqCst) == vk {
        CAPTURE_SWALLOW_UP.store(0, Ordering::SeqCst);
        return true;
    }

    let hot = HOT_VK.load(Ordering::SeqCst);
    if hot != 0 && vk == hot {
        let need = HOT_MODS.load(Ordering::SeqCst);
        if down {
            if IS_DOWN.load(Ordering::SeqCst) {
                return SUPPRESS.load(Ordering::SeqCst); // auto-repeat
            }
            if mods_before & need == need {
                IS_DOWN.store(true, Ordering::SeqCst);
                emit(HotkeyEvent::Down);
                return SUPPRESS.load(Ordering::SeqCst);
            }
            return false;
        }
        if up && IS_DOWN.swap(false, Ordering::SeqCst) {
            emit(HotkeyEvent::Up);
            return SUPPRESS.load(Ordering::SeqCst);
        }
        return false;
    }
    if vk == VK_ESCAPE && down && ACTIVE.load(Ordering::SeqCst) {
        emit(HotkeyEvent::Cancel);
        return true;
    }
    false
}

/// Install the hook on a dedicated thread. Call once.
pub fn start_hook(cb: Callback) -> Result<(), String> {
    if CALLBACK.set(cb).is_err() {
        return Err("Hook already started".into());
    }
    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    std::thread::Builder::new()
        .name("halo-hotkey".into())
        .spawn(move || unsafe {
            let hmod: HINSTANCE = match GetModuleHandleW(None) {
                Ok(m) => m.into(),
                Err(e) => {
                    let _ = tx.send(Err(e.to_string()));
                    return;
                }
            };
            match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), hmod, 0) {
                Ok(_hook) => {
                    let _ = tx.send(Ok(()));
                }
                Err(e) => {
                    let _ = tx.send(Err(format!("Couldn't install the keyboard hook: {e}")));
                    return;
                }
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .map_err(|e| e.to_string())?;
    rx.recv().map_err(|_| "Hook thread exited".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_and_release_right_alt() {
        set_hotkey(0xA5, 0);
        assert!(handle(0xA5, true, false));
        assert!(IS_DOWN.load(Ordering::SeqCst));
        assert!(handle(0xA5, true, false)); // repeat swallowed
        assert!(handle(0xA5, false, true));
        assert!(!IS_DOWN.load(Ordering::SeqCst));
        assert!(!handle(0x41, true, false));
    }
}
