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
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, PostThreadMessageW, SetWindowsHookExW,
    SetTimer, TranslateMessage, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    WM_TIMER,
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
/// HALO_DEBUG_KEYS=1: log what the hook sees (stderr; the CI UI test reads it).
static DEBUG: AtomicBool = AtomicBool::new(false);

const VK_ESCAPE: u32 = 0x1B;
/// Posted to the hook thread: take the hook out and put it back in, so it is
/// first in the system's chain of low-level keyboard hooks again.
const WM_REHOOK: u32 = WM_APP + 0x48;
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
/// HALO_NO_REHOOK=1 turns re-hooking off (diagnostics in the CI UI test).
static NO_REHOOK: AtomicBool = AtomicBool::new(false);

/// Re-install the hook (on the hook thread). Halo calls this when its own
/// window is activated: low-level hooks run newest first, and a hook another
/// component installed after Halo's (see win-ui-test.ps1) can end the chain
/// before Halo's hook is reached.
pub fn rehook() {
    if NO_REHOOK.load(Ordering::Relaxed) {
        return;
    }
    let tid = HOOK_THREAD.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_REHOOK, WPARAM(0), LPARAM(0));
        }
    }
}

fn foreground_pid() -> u32 {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        pid
    }
}

pub fn set_hotkey(vk: u32, mods: u8) {
    HOT_VK.store(vk, Ordering::SeqCst);
    HOT_MODS.store(mods, Ordering::SeqCst);
    IS_DOWN.store(false, Ordering::SeqCst);
}

pub fn set_active(on: bool) {
    ACTIVE.store(on, Ordering::SeqCst);
}

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::SeqCst)
}

pub fn set_suppress(on: bool) {
    SUPPRESS.store(on, Ordering::SeqCst);
}

/// Next key pressed is reported as `Captured` (and swallowed) instead of acting as the hotkey.
///
/// The hook sees every key whichever window is in front, Halo's own included,
/// so recording works with the Settings page focused (the page also listens
/// for keys itself as a fallback; see ui/js/keyrec.js). Esc cancels.
pub fn set_capture(on: bool) {
    CAPTURE_PENDING.store(0, Ordering::SeqCst);
    CAPTURE.store(on, Ordering::SeqCst);
    if DEBUG.load(Ordering::Relaxed) {
        eprintln!("[halo] hook: recording {}", if on { "on" } else { "off" });
    }
}

/// Still waiting for a key in "press a key" mode.
pub fn is_capturing() -> bool {
    CAPTURE.load(Ordering::SeqCst)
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
            let swallow = handle(vk, down, up);
            if DEBUG.load(Ordering::Relaxed) {
                eprintln!(
                    "[halo] hook: vk={vk:#04x} msg={msg:#06x} flags={:#04x} capture={} swallow={swallow} fg_pid={} own_pid={}",
                    kb.flags.0,
                    CAPTURE.load(Ordering::SeqCst),
                    foreground_pid(),
                    std::process::id()
                );
            }
            if swallow {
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
        // While recording nothing acts as the dictation key, and every key
        // press is swallowed so it reaches no app (Alt can't open a menu).
        if down && vk == VK_ESCAPE {
            CAPTURE.store(false, Ordering::SeqCst);
            CAPTURE_PENDING.store(0, Ordering::SeqCst);
            CAPTURE_SWALLOW_UP.store(vk, Ordering::SeqCst);
            emit(HotkeyEvent::CaptureCancelled);
            return true;
        }
        if down {
            if is_modifier(vk) {
                // The latest modifier wins: AltGr sends a fake Left Ctrl
                // first, then Right Alt, and Right Alt is the key meant.
                CAPTURE_PENDING.store(vk, Ordering::SeqCst);
            } else {
                CAPTURE.store(false, Ordering::SeqCst);
                CAPTURE_SWALLOW_UP.store(vk, Ordering::SeqCst);
                emit(HotkeyEvent::Captured { vk, mods: mods_before });
            }
            return true;
        }
        if up {
            // A modifier let go with no other key pressed: that modifier alone
            // is the new key (the last one pressed, see above).
            let pending = CAPTURE_PENDING.load(Ordering::SeqCst);
            if pending != 0 && is_modifier(vk) {
                CAPTURE.store(false, Ordering::SeqCst);
                CAPTURE_PENDING.store(0, Ordering::SeqCst);
                emit(HotkeyEvent::Captured { vk: pending, mods: 0 });
                return true;
            }
            return false;
        }
        return false;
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
    DEBUG.store(std::env::var_os("HALO_DEBUG_KEYS").is_some(), Ordering::SeqCst);
    NO_REHOOK.store(std::env::var_os("HALO_NO_REHOOK").is_some(), Ordering::SeqCst);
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
            let mut hook: HHOOK = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), hmod, 0) {
                Ok(h) => {
                    HOOK_THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
                    let _ = tx.send(Ok(()));
                    h
                }
                Err(e) => {
                    let _ = tx.send(Err(format!("Couldn't install the keyboard hook: {e}")));
                    return;
                }
            };
            // HALO_REHOOK_EVERY_MS (CI diagnostics): re-install on a timer too.
            let every: u32 = std::env::var("HALO_REHOOK_EVERY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
            if every > 0 {
                SetTimer(None, 0, every, None);
            }
            let mut timer_rehooks = 0u32;
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.hwnd.0.is_null() && msg.message == WM_TIMER && every > 0 {
                    if let Ok(h) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), hmod, 0) {
                        let _ = UnhookWindowsHookEx(hook);
                        hook = h;
                        timer_rehooks += 1;
                        if DEBUG.load(Ordering::Relaxed) && timer_rehooks % 25 == 1 {
                            eprintln!("[halo] hook: timer re-install #{timer_rehooks} (fg_pid={})", foreground_pid());
                        }
                    }
                    continue;
                }
                if msg.hwnd.0.is_null() && msg.message == WM_REHOOK {
                    // New hook first, then drop the old one, so no key slips through.
                    match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), hmod, 0) {
                        Ok(h) => {
                            let _ = UnhookWindowsHookEx(hook);
                            hook = h;
                            if DEBUG.load(Ordering::Relaxed) {
                                eprintln!("[halo] hook: re-installed (fg_pid={})", foreground_pid());
                            }
                        }
                        Err(e) => eprintln!("[halo] hook: re-install failed: {e}"),
                    }
                    continue;
                }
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

    // The hook's state is global, so the tests run one at a time.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn reset() {
        set_capture(false);
        CAPTURE_SWALLOW_UP.store(0, Ordering::SeqCst);
        HELD.store(0, Ordering::SeqCst);
        IS_DOWN.store(false, Ordering::SeqCst);
        ACTIVE.store(false, Ordering::SeqCst);
        SUPPRESS.store(true, Ordering::SeqCst);
    }

    #[test]
    fn hold_and_release_right_alt() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        set_hotkey(0xA5, 0);
        assert!(handle(0xA5, true, false));
        assert!(IS_DOWN.load(Ordering::SeqCst));
        assert!(handle(0xA5, true, false)); // repeat swallowed
        assert!(handle(0xA5, false, true));
        assert!(!IS_DOWN.load(Ordering::SeqCst));
        assert!(!handle(0x41, true, false));
    }

    // Recording ("press a key"): the key is swallowed, never starts dictation,
    // and is reported the same whatever window is in front (the hook has no
    // notion of the foreground window at all).
    #[test]
    fn capture_function_key_swallows_and_never_dictates() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        set_hotkey(0x77, 0); // F8 is the current key
        set_capture(true);
        assert!(is_capturing());
        // Pressing the current key while recording records it again, no dictation.
        assert!(handle(0x77, true, false));
        assert!(!is_capturing());
        assert!(!IS_DOWN.load(Ordering::SeqCst));
        assert!(handle(0x77, false, true)); // its key-up is swallowed too
        assert!(!IS_DOWN.load(Ordering::SeqCst));
    }

    #[test]
    fn capture_left_alt_alone_and_altgr() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        set_hotkey(0xA5, 0);
        set_capture(true);
        assert!(handle(0xA4, true, false)); // Left Alt down: swallowed (no menu)
        assert!(is_capturing());
        assert!(handle(0xA4, false, true)); // up: recorded
        assert!(!is_capturing());
        // AltGr = fake Left Ctrl + Right Alt.
        set_capture(true);
        assert!(handle(0xA2, true, false));
        assert!(handle(0xA5, true, false));
        assert!(handle(0xA5, false, true));
        assert!(!is_capturing());
        assert!(!IS_DOWN.load(Ordering::SeqCst), "Right Alt must not start dictation while recording");
    }

    #[test]
    fn capture_combo_and_escape_cancels() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        set_hotkey(0xA5, 0);
        set_capture(true);
        assert!(handle(0x1B, true, false)); // Esc: cancel
        assert!(!is_capturing());
        assert!(handle(0x1B, false, true)); // and its key-up is swallowed
        // Hotkey unchanged and still works.
        assert!(handle(0xA5, true, false));
        assert!(IS_DOWN.load(Ordering::SeqCst));
        assert!(handle(0xA5, false, true));
        // Ctrl+F9
        set_capture(true);
        assert!(handle(0xA2, true, false));
        assert!(handle(0x78, true, false));
        assert!(!is_capturing());
        assert!(handle(0x78, false, true));
        assert!(!handle(0xA2, false, true)); // Ctrl's up goes through
    }
}
