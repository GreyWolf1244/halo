//! X11: the hold-to-talk key through a passive key grab (XGrabKey), key capture
//! through a short keyboard grab, typing through XTest, and the active window's
//! process and title through EWMH properties.

use crate::keymap::{self, MODIFIER_KEYCODES};
use halo_win::{HotkeyEvent, MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_WIN};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt as _, GrabMode, GrabStatus, KeyButMask, ModMask, Window};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

type Callback = Box<dyn Fn(HotkeyEvent) + Send + Sync>;

static HOT_VK: AtomicU32 = AtomicU32::new(halo_win::keys::VK_RMENU);
static HOT_MODS: AtomicU8 = AtomicU8::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static CAPTURE: AtomicBool = AtomicBool::new(false);
static GRAB_ERROR: Mutex<Option<String>> = Mutex::new(None);

pub fn set_hotkey(vk: u32, mods: u8) {
    HOT_VK.store(vk, Ordering::SeqCst);
    HOT_MODS.store(mods, Ordering::SeqCst);
}
pub fn set_active(on: bool) {
    ACTIVE.store(on, Ordering::SeqCst);
}
pub fn set_capture(on: bool) {
    CAPTURE.store(on, Ordering::SeqCst);
}
pub fn is_capturing() -> bool {
    CAPTURE.load(Ordering::SeqCst)
}
pub fn grab_error() -> Option<String> {
    GRAB_ERROR.lock().unwrap().clone()
}

const ESC_KEYCODE: u8 = 9;

fn mod_mask(mods: u8) -> u16 {
    let mut m = 0u16;
    if mods & MOD_CTRL != 0 {
        m |= u16::from(ModMask::CONTROL);
    }
    if mods & MOD_SHIFT != 0 {
        m |= u16::from(ModMask::SHIFT);
    }
    if mods & MOD_ALT != 0 {
        m |= u16::from(ModMask::M1);
    }
    if mods & MOD_WIN != 0 {
        m |= u16::from(ModMask::M4);
    }
    m
}

fn mods_from_state(state: KeyButMask) -> u8 {
    let s = u16::from(state);
    let mut m = 0;
    if s & u16::from(KeyButMask::CONTROL) != 0 {
        m |= MOD_CTRL;
    }
    if s & u16::from(KeyButMask::SHIFT) != 0 {
        m |= MOD_SHIFT;
    }
    if s & u16::from(KeyButMask::MOD1) != 0 {
        m |= MOD_ALT;
    }
    if s & u16::from(KeyButMask::MOD4) != 0 {
        m |= MOD_WIN;
    }
    m
}

/// Grab (or ungrab) one key on the root window. With no modifiers required the
/// key is grabbed with any modifiers held; otherwise the exact modifiers, with
/// and without Caps Lock / Num Lock.
fn grab(conn: &RustConnection, root: Window, keycode: u8, mods: u8, on: bool) -> Result<(), String> {
    let variants: Vec<u16> = if mods == 0 {
        vec![u16::from(ModMask::ANY)]
    } else {
        let base = mod_mask(mods);
        let lock = u16::from(ModMask::LOCK);
        let num = u16::from(ModMask::M2);
        vec![base, base | lock, base | num, base | lock | num]
    };
    for m in variants {
        let mm = ModMask::from(m);
        if on {
            conn.grab_key(false, root, mm, keycode, GrabMode::ASYNC, GrabMode::ASYNC)
                .map_err(|e| e.to_string())?
                .check()
                .map_err(|e| format!("Another app already uses that key ({e:?})"))?;
        } else {
            let _ = conn.ungrab_key(keycode, root, mm).map(|c| c.ignore_error());
        }
    }
    Ok(())
}

/// Start the key thread. Returns once the first grab has been attempted.
pub fn start(cb: Callback) -> Result<(), String> {
    let (conn, screen) = x11rb::connect(None).map_err(|e| format!("Couldn't connect to the X server: {e}"))?;
    let root = conn.setup().roots[screen].root;
    // Without this, a held key sends Release/Press pairs on auto-repeat.
    if conn.xkb_use_extension(1, 0).ok().and_then(|c| c.reply().ok()).map(|r| r.supported).unwrap_or(false) {
        let flag = xkb::PerClientFlag::DETECTABLE_AUTO_REPEAT;
        let _ = conn
            .xkb_per_client_flags(xkb::ID::USE_CORE_KBD.into(), flag, flag, xkb::BoolCtrl::from(0u32), xkb::BoolCtrl::from(0u32), xkb::BoolCtrl::from(0u32))
            .map(|c| c.reply());
    }
    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    std::thread::Builder::new()
        .name("halo-x11-keys".into())
        .spawn(move || run(conn, root, cb, tx))
        .map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(3)).unwrap_or(Ok(()))
}

fn run(conn: RustConnection, root: Window, cb: Callback, ready: std::sync::mpsc::Sender<Result<(), String>>) {
    let mut ready = Some(ready);
    // What is grabbed right now.
    let mut grabbed: Option<(u8, u8)> = None;
    let mut applied: Option<(u32, u8)> = None;
    let mut esc_grabbed = false;
    let mut kb_grabbed = false;
    let mut is_down = false;
    let mut capture_pending: Option<u8> = None;
    loop {
        // Apply the wanted state.
        let want_vk = HOT_VK.load(Ordering::SeqCst);
        let want_mods = HOT_MODS.load(Ordering::SeqCst);
        if applied != Some((want_vk, want_mods)) && !CAPTURE.load(Ordering::SeqCst) {
            applied = Some((want_vk, want_mods));
            if let Some((kc, m)) = grabbed.take() {
                let _ = grab(&conn, root, kc, m, false);
            }
            is_down = false;
            let mut err = None;
            if want_vk != 0 {
                match keymap::x_keycode(want_vk) {
                    Some(kc) => match grab(&conn, root, kc, want_mods, true) {
                        Ok(()) => grabbed = Some((kc, want_mods)),
                        Err(e) => err = Some(e),
                    },
                    None => err = Some("Halo can't use that key on Linux; pick another one".into()),
                }
            }
            *GRAB_ERROR.lock().unwrap() = err.clone();
            if let Some(tx) = ready.take() {
                let _ = tx.send(err.map(Err).unwrap_or(Ok(())));
            }
        }
        let want_esc = ACTIVE.load(Ordering::SeqCst);
        if want_esc != esc_grabbed {
            let _ = grab(&conn, root, ESC_KEYCODE, 0, want_esc);
            esc_grabbed = want_esc;
        }
        let want_kb = CAPTURE.load(Ordering::SeqCst);
        if want_kb != kb_grabbed {
            if want_kb {
                let ok = conn
                    .grab_keyboard(false, root, x11rb::CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC)
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .map(|r| r.status == GrabStatus::SUCCESS)
                    .unwrap_or(false);
                if ok {
                    kb_grabbed = true;
                    capture_pending = None;
                } else {
                    // Someone else holds the keyboard; try again next tick.
                }
            } else {
                let _ = conn.ungrab_keyboard(x11rb::CURRENT_TIME);
                kb_grabbed = false;
            }
        }
        let _ = conn.flush();

        // Drain events.
        loop {
            let ev = match conn.poll_for_event() {
                Ok(Some(ev)) => ev,
                Ok(None) => break,
                Err(e) => {
                    eprintln!("[halo] X connection lost: {e}");
                    return;
                }
            };
            match ev {
                Event::KeyPress(e) => {
                    let kc = e.detail;
                    if kb_grabbed {
                        if kc == ESC_KEYCODE {
                            // Esc cancels recording; the key stays as it was.
                            let _ = conn.ungrab_keyboard(x11rb::CURRENT_TIME);
                            let _ = conn.flush();
                            kb_grabbed = false;
                            CAPTURE.store(false, Ordering::SeqCst);
                            cb(HotkeyEvent::CaptureCancelled);
                        } else if MODIFIER_KEYCODES.contains(&kc) {
                            capture_pending.get_or_insert(kc);
                        } else if let Some(vk) = keymap::vk_from_x_keycode(kc) {
                            finish_capture(&conn, &mut kb_grabbed, &cb, vk, mods_from_state(e.state));
                        }
                        continue;
                    }
                    if kc == ESC_KEYCODE && ACTIVE.load(Ordering::SeqCst) {
                        cb(HotkeyEvent::Cancel);
                        continue;
                    }
                    // Recording a new key but the keyboard grab hasn't
                    // succeeded yet (the page records it instead): the old key
                    // must not start dictation meanwhile.
                    if Some(kc) == grabbed.map(|g| g.0) && !is_down && !CAPTURE.load(Ordering::SeqCst) {
                        is_down = true;
                        cb(HotkeyEvent::Down);
                    }
                }
                Event::KeyRelease(e) => {
                    let kc = e.detail;
                    if kb_grabbed {
                        if capture_pending == Some(kc) {
                            if let Some(vk) = keymap::vk_from_x_keycode(kc) {
                                finish_capture(&conn, &mut kb_grabbed, &cb, vk, 0);
                            }
                        }
                        continue;
                    }
                    if Some(kc) == grabbed.map(|g| g.0) && is_down {
                        is_down = false;
                        cb(HotkeyEvent::Up);
                    }
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

fn finish_capture(conn: &RustConnection, kb_grabbed: &mut bool, cb: &Callback, vk: u32, mods: u8) {
    let _ = conn.ungrab_keyboard(x11rb::CURRENT_TIME);
    let _ = conn.flush();
    *kb_grabbed = false;
    CAPTURE.store(false, Ordering::SeqCst);
    cb(HotkeyEvent::Captured { vk, mods });
}

// ------------------------------------------------------------------ typing

struct Injector {
    conn: RustConnection,
    root: Window,
    min_kc: u8,
    per: usize,
    syms: Vec<u32>,
}

static INJECTOR: OnceLock<Mutex<Option<Injector>>> = OnceLock::new();

fn injector() -> &'static Mutex<Option<Injector>> {
    INJECTOR.get_or_init(|| Mutex::new(None))
}

impl Injector {
    fn connect() -> Result<Injector, String> {
        let (conn, screen) = x11rb::connect(None).map_err(|e| format!("Couldn't connect to the X server: {e}"))?;
        let root = conn.setup().roots[screen].root;
        conn.xtest_get_version(2, 2)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|_| "The X server doesn't allow simulated typing (XTest is missing)".to_string())?;
        let mut me = Injector { conn, root, min_kc: 8, per: 1, syms: vec![] };
        me.reload_map()?;
        Ok(me)
    }

    fn reload_map(&mut self) -> Result<(), String> {
        let setup = self.conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let r = self.conn.get_keyboard_mapping(min, max - min + 1).map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
        self.min_kc = min;
        self.per = r.keysyms_per_keycode.max(1) as usize;
        self.syms = r.keysyms;
        Ok(())
    }

    /// Keycode and whether Shift is needed, for a keysym on levels 1-2.
    fn find(&self, sym: u32) -> Option<(u8, bool)> {
        for (i, chunk) in self.syms.chunks(self.per).enumerate() {
            let kc = self.min_kc as usize + i;
            if kc > 255 {
                break;
            }
            if chunk.first() == Some(&sym) {
                return Some((kc as u8, false));
            }
            if chunk.get(1) == Some(&sym) {
                return Some((kc as u8, true));
            }
        }
        // Letters: the keymap usually lists only the lowercase keysym on level 1.
        if (0x41..=0x5a).contains(&sym) {
            return self.find(sym + 0x20).map(|(kc, _)| (kc, true));
        }
        None
    }

    fn free_keycodes(&self) -> Vec<u8> {
        self.syms
            .chunks(self.per)
            .enumerate()
            .filter(|(_, c)| c.iter().all(|&s| s == 0))
            .map(|(i, _)| self.min_kc as usize + i)
            .filter(|&kc| kc <= 255 && kc > 8)
            .map(|kc| kc as u8)
            .rev()
            .collect()
    }

    fn key(&self, kc: u8, down: bool) {
        let t = if down { xproto::KEY_PRESS_EVENT } else { xproto::KEY_RELEASE_EVENT };
        let _ = self.conn.xtest_fake_input(t, kc, x11rb::CURRENT_TIME, self.root, 0, 0, 0);
    }

    fn sync(&self) {
        let _ = self.conn.flush();
        let _ = self.conn.get_input_focus().map(|c| c.reply());
    }

    fn tap_sym(&self, sym: u32, shift_kc: u8, paced: bool) -> bool {
        let Some((kc, shift)) = self.find(sym) else { return false };
        if shift {
            self.key(shift_kc, true);
        }
        self.key(kc, true);
        self.key(kc, false);
        if shift {
            self.key(shift_kc, false);
        }
        if paced {
            self.sync();
            // v0.1.9: 1 ms (was 2): the sync above already waits for the X server
            // to take the key; this only paces the target app. Halves the fixed
            // cost of typing (about 80 ms saved on an 80-character dictation).
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    fn type_text(&mut self, text: &str, soft_newlines: bool) -> Result<(), String> {
        self.type_text_with(text, soft_newlines, true)
    }

    /// `paced`: a round trip and 1 ms after every character (v0.2.1). Unpaced
    /// (v0.2.2): the keys go out in order without waiting, with a round trip
    /// every BATCH characters so the request queue stays short. The X server
    /// delivers them in order and each event carries the modifier state of
    /// its moment, so Shift+letter pairs can't get mixed up.
    fn type_text_with(&mut self, text: &str, soft_newlines: bool, paced: bool) -> Result<(), String> {
        const BATCH: usize = 32;
        self.reload_map()?;
        let shift_kc = self.find(keymap::XK_SHIFT_L).map(|(k, _)| k).unwrap_or(50);
        // Characters the current layout can't type get a spare keycode, mapped
        // for the duration of this call (how xdotool does it).
        let mut missing: Vec<u32> = vec![];
        for c in text.chars() {
            let s = keymap::char_keysym(c);
            if self.find(s).is_none() && !missing.contains(&s) {
                missing.push(s);
            }
        }
        let free = self.free_keycodes();
        if missing.len() > free.len() {
            return Err("Too many characters this keyboard layout can't type".into());
        }
        let mut remapped: Vec<u8> = vec![];
        for (sym, &kc) in missing.iter().zip(free.iter()) {
            let row: Vec<u32> = (0..self.per).map(|i| if i < 2 { *sym } else { 0 }).collect();
            let _ = self.conn.change_keyboard_mapping(1, kc, self.per as u8, &row);
            remapped.push(kc);
        }
        if !remapped.is_empty() {
            self.sync();
            // Give the focused app a moment to pick up the new keymap.
            std::thread::sleep(Duration::from_millis(40));
            self.reload_map()?;
        }
        for (i, c) in text.chars().enumerate() {
            let s = keymap::char_keysym(c);
            let soft = s == keymap::XK_RETURN && soft_newlines;
            if soft {
                self.key(shift_kc, true);
            }
            let ok = self.tap_sym(s, shift_kc, paced);
            if soft {
                self.key(shift_kc, false);
                self.sync();
            }
            if !paced && (i + 1) % BATCH == 0 {
                self.sync();
            }
            if !ok {
                self.restore(&remapped);
                return Err(format!("Couldn't type “{c}” on this keyboard layout"));
            }
        }
        self.sync();
        self.restore(&remapped);
        Ok(())
    }

    fn restore(&self, kcs: &[u8]) {
        if kcs.is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(30));
        let row = vec![0u32; self.per];
        for &kc in kcs {
            let _ = self.conn.change_keyboard_mapping(1, kc, self.per as u8, &row);
        }
        self.sync();
    }

    /// `paced` (v0.2.1): 8 ms after each press, 4 ms after each release.
    /// Unpaced (v0.2.2): in order with one round trip; the server applies
    /// the modifier before the letter either way.
    fn chord_with(&mut self, syms: &[u32], paced: bool) -> Result<(), String> {
        self.reload_map()?;
        let kcs: Vec<u8> = syms.iter().map(|&s| self.find(s).map(|(k, _)| k).ok_or_else(|| format!("No key for keysym {s:#x}"))).collect::<Result<_, _>>()?;
        for &k in &kcs {
            self.key(k, true);
            if paced {
                self.sync();
                std::thread::sleep(Duration::from_millis(8));
            }
        }
        for &k in kcs.iter().rev() {
            self.key(k, false);
            if paced {
                self.sync();
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        self.sync();
        Ok(())
    }

    fn modifiers_down(&self) -> bool {
        let Ok(r) = self.conn.query_keymap().map_err(|_| ()).and_then(|c| c.reply().map_err(|_| ())) else { return false };
        MODIFIER_KEYCODES.iter().any(|&kc| r.keys[(kc / 8) as usize] & (1 << (kc % 8)) != 0)
    }

    fn atom(&self, name: &str) -> Option<u32> {
        self.conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok().map(|r| r.atom)
    }

    fn prop(&self, win: Window, name: &str, ty: u32) -> Option<Vec<u8>> {
        let a = self.atom(name)?;
        let r = self.conn.get_property(false, win, a, ty, 0, 4096).ok()?.reply().ok()?;
        if r.value.is_empty() {
            None
        } else {
            Some(r.value)
        }
    }

    fn active_window(&self) -> Option<ActiveWindow> {
        let v = self.prop(self.root, "_NET_ACTIVE_WINDOW", AtomEnum::WINDOW.into())?;
        let win = u32::from_ne_bytes(v.get(0..4)?.try_into().ok()?);
        if win == 0 {
            return None;
        }
        let utf8 = self.atom("UTF8_STRING").unwrap_or(0);
        let title = self
            .prop(win, "_NET_WM_NAME", utf8)
            .or_else(|| self.prop(win, "WM_NAME", AtomEnum::STRING.into()))
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        let class = self
            .prop(win, "WM_CLASS", AtomEnum::STRING.into())
            .map(|b| b.split(|&c| c == 0).filter(|s| !s.is_empty()).last().map(|s| String::from_utf8_lossy(s).into_owned()).unwrap_or_default())
            .unwrap_or_default();
        let pid = self.prop(win, "_NET_WM_PID", AtomEnum::CARDINAL.into()).and_then(|b| b.get(0..4).map(|x| u32::from_ne_bytes(x.try_into().unwrap())));
        Some(ActiveWindow { id: win, title, class, pid })
    }
}

#[derive(Debug, Clone, Default)]
pub struct ActiveWindow {
    pub id: u32,
    pub title: String,
    pub class: String,
    pub pid: Option<u32>,
}

fn with_injector<T>(f: impl FnOnce(&mut Injector) -> Result<T, String>) -> Result<T, String> {
    let mut g = injector().lock().unwrap();
    if g.is_none() {
        *g = Some(Injector::connect()?);
    }
    let r = f(g.as_mut().unwrap());
    if r.is_err() {
        // Reconnect next time in case the connection broke.
        *g = None;
    }
    r
}

pub fn type_text(text: &str, soft_newlines: bool) -> Result<(), String> {
    with_injector(|i| i.type_text(text, soft_newlines))
}

/// v0.2.2 typing: no wait between characters (see `type_text_with`).
pub fn type_text_fast(text: &str, soft_newlines: bool) -> Result<(), String> {
    with_injector(|i| i.type_text_with(text, soft_newlines, false))
}

/// Ctrl+V (Ctrl+Shift+V in terminals).
pub fn paste_keys(terminal: bool) -> Result<(), String> {
    paste_keys_with(terminal, true)
}

pub fn paste_keys_with(terminal: bool, paced: bool) -> Result<(), String> {
    with_injector(|i| {
        if terminal {
            i.chord_with(&[keymap::XK_CONTROL_L, keymap::XK_SHIFT_L, keymap::XK_V], paced)
        } else {
            i.chord_with(&[keymap::XK_CONTROL_L, keymap::XK_V], paced)
        }
    })
}

pub fn wait_modifiers_released(max_ms: u64) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(max_ms) {
        let down = with_injector(|i| Ok(i.modifiers_down())).unwrap_or(false);
        if !down {
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

pub fn active_window() -> Option<ActiveWindow> {
    with_injector(|i| Ok(i.active_window())).ok().flatten()
}

/// The global pointer, for dragging the pill: once its window is only as big
/// as the pill, the pointer leaves it mid-drag and the page stops seeing it.
pub struct Pointer {
    conn: RustConnection,
    root: Window,
}

impl Pointer {
    pub fn open() -> Option<Pointer> {
        let (conn, screen) = RustConnection::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        Some(Pointer { conn, root })
    }

    /// (root x, root y, left button down) in X pixels.
    pub fn query(&self) -> Option<(i32, i32, bool)> {
        let r = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        Some((r.root_x as i32, r.root_y as i32, u16::from(r.mask) & u16::from(KeyButMask::BUTTON1) != 0))
    }
}

// ------------------------------------------------------------------ window focus
//
// Hardening that came with the v0.1.3 first-run typing fix (the typing bug
// itself was in the onboarding page): make sure Halo's main window gets the
// keyboard when Halo opens it, and that the pill never can. Every GTK window
// advertises WM_TAKE_FOCUS, which xfwm4 and others read as "focusable" even
// when the window says input = False; and Tauri's own focus request is a no-op
// right after a window is shown on Linux.

fn intern(conn: &RustConnection, name: &str) -> Option<u32> {
    conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok().map(|r| r.atom)
}

/// Make `win` impossible to focus: WM_HINTS input = False and no
/// WM_TAKE_FOCUS in WM_PROTOCOLS (the "No Input" model in ICCCM). Window
/// managers then never give it the keyboard or make it the active window.
/// Call after the window exists and before it is mapped; returns once the X
/// server has the change.
pub fn make_unfocusable(win: u32) -> Result<(), String> {
    let (conn, _) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let wm_hints = u32::from(AtomEnum::WM_HINTS);
    // WM_HINTS: flags, input, initial_state, icon_pixmap, icon_window, icon_x, icon_y, icon_mask, window_group
    let mut hints: Vec<u32> = conn
        .get_property(false, win, wm_hints, wm_hints, 0, 9)
        .map_err(|e| e.to_string())?
        .reply()
        .ok()
        .and_then(|r| r.value32().map(|v| v.collect()))
        .unwrap_or_default();
    hints.resize(9, 0);
    hints[0] |= 1; // InputHint
    hints[1] = 0; // input = False
    conn.change_property32(xproto::PropMode::REPLACE, win, wm_hints, wm_hints, &hints).map_err(|e| e.to_string())?;
    if let (Some(protocols), Some(take)) = (intern(&conn, "WM_PROTOCOLS"), intern(&conn, "WM_TAKE_FOCUS")) {
        let have: Vec<u32> = conn
            .get_property(false, win, protocols, AtomEnum::ATOM, 0, 64)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|v| v.collect()))
            .unwrap_or_default();
        let keep: Vec<u32> = have.into_iter().filter(|&a| a != take).collect();
        conn.change_property32(xproto::PropMode::REPLACE, win, protocols, AtomEnum::ATOM, &keep).map_err(|e| e.to_string())?;
    }
    // Round trip: the server has applied both before we return.
    conn.get_input_focus().map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
    Ok(())
}

/// Ask the window manager to activate `win` (raise it and give it the
/// keyboard). `pager` sends the request as source 2 ("pager"), which window
/// managers honour even with focus-stealing prevention on; Halo uses it only
/// for its own main window, right after the user launched or opened it.
pub fn activate_window(win: u32, time: u32, pager: bool) -> Result<(), String> {
    let (conn, screen) = x11rb::connect(None).map_err(|e| e.to_string())?;
    let root = conn.setup().roots[screen].root;
    let atom = intern(&conn, "_NET_ACTIVE_WINDOW").ok_or("no _NET_ACTIVE_WINDOW")?;
    let data = xproto::ClientMessageData::from([if pager { 2 } else { 1 }, time, 0, 0, 0]);
    let ev = xproto::ClientMessageEvent::new(32, win, atom, data);
    conn.send_event(false, root, xproto::EventMask::SUBSTRUCTURE_REDIRECT | xproto::EventMask::SUBSTRUCTURE_NOTIFY, ev)
        .map_err(|e| e.to_string())?;
    conn.get_input_focus().map_err(|e| e.to_string())?.reply().map_err(|e| e.to_string())?;
    Ok(())
}

/// The window that has the keyboard right now (0 = none / pointer root).
pub fn input_focus() -> u32 {
    let Ok((conn, _)) = x11rb::connect(None) else { return 0 };
    conn.get_input_focus().ok().and_then(|c| c.reply().ok()).map(|r| r.focus).unwrap_or(0)
}
