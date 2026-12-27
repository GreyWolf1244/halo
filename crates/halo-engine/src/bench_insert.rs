//! halo-bench e2e: the insert step, into a real text field, timed until the
//! field holds the whole text (built with `--features e2e`).
//!
//! - Linux (X11, CI: Xvfb + xfwm4): a GTK 3 TextView in a small Python window
//!   (scripts/e2e-field.py) that reports its character count on every change;
//!   Halo's own XTest typing / clipboard paste (halo-linux) put the text in.
//! - Windows (the runner's desktop): a Win32 multi-line EDIT window in this
//!   process; Halo's own SendInput typing / clipboard paste (halo-win).
//!
//! The steps around the keystrokes mirror the app's insert stage
//! (src-tauri/src/pipeline.rs, step 5): look up the focused field, classify
//! it, pick type or paste, wait for modifiers, then insert.

#![allow(dead_code)]

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct InsertTiming {
    /// Focused-field lookup + classification.
    pub focus_ms: f64,
    /// Fixed waits before the keys (modifier check, settle sleep).
    pub settle_ms: f64,
    /// Until the insert call returned.
    pub inject_ms: f64,
    /// From the start of the insert stage until the field held the whole text.
    pub visible_ms: f64,
    pub method: String,
    pub chars: usize,
    /// The field ended up with exactly the text.
    pub ok: bool,
}

pub fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// How the insert stage runs.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum InsertPath {
    /// v0.2.1 as released: focus lookup at insert time, 40 ms settle, XTest
    /// typing with a round trip + 1 ms per character (Linux) / SendInput in
    /// batches of 96 events (Windows); paste for text over 240 characters.
    V021,
    /// v0.2.2 (see pipeline.rs): focus looked up at release beside the
    /// speech model, no settle sleep, fast typing / paste.
    New,
}

#[cfg(all(feature = "e2e", any(target_os = "linux", windows)))]
pub use imp::Field;

#[cfg(not(all(feature = "e2e", any(target_os = "linux", windows))))]
pub struct Field;
#[cfg(not(all(feature = "e2e", any(target_os = "linux", windows))))]
impl Field {
    pub fn open() -> Result<Field, String> {
        Err("built without --features e2e".into())
    }
    pub fn insert(&mut self, _t: &str, _p: InsertPath, _pre: Option<(halo_core::field::FocusInfo, f64)>) -> InsertTiming {
        InsertTiming::default()
    }
    pub fn raw(&mut self, _t: &str, _paste: bool, _fast: bool) -> InsertTiming {
        InsertTiming::default()
    }
    pub fn clear(&mut self) {}
    pub fn focus_info() -> halo_core::field::FocusInfo {
        Default::default()
    }
}

#[cfg(all(feature = "e2e", any(target_os = "linux", windows)))]
mod common {
    use super::*;
    use halo_core::field::{self, FocusInfo, InsertMethod};

    #[cfg(target_os = "linux")]
    pub use halo_linux as plat;
    #[cfg(windows)]
    pub use halo_win as plat;

    pub fn focus_info() -> FocusInfo {
        plat::focus_info()
    }

    /// The app's insert stage (pipeline.rs step 5) up to the keys being sent.
    /// `pre`: the focus info looked up at release (v0.2.2) and how long that took.
    pub fn insert_stage(text: &str, path: InsertPath, pre: Option<(FocusInfo, f64)>) -> InsertTiming {
        let t = Instant::now();
        let long = text.chars().count() > field::LONG_TEXT_CHARS;
        let focus = match (&path, pre) {
            (InsertPath::New, Some((f, _))) => f,
            _ => plat::focus_info(),
        };
        let target = field::classify(&focus, long);
        let mut out = InsertTiming { chars: text.chars().count(), ..Default::default() };
        out.focus_ms = ms(t);
        let ts = Instant::now();
        plat::wait_modifiers_released(800);
        if path == InsertPath::V021 {
            std::thread::sleep(Duration::from_millis(40));
        }
        out.settle_ms = ms(ts);
        let r = match (path, target.method) {
            (InsertPath::V021, InsertMethod::Type) => {
                out.method = "typed".into();
                plat::type_text(text, target.soft_newlines).or_else(|_| {
                    out.method = "pasted".into();
                    plat::paste_text(text, true)
                })
            }
            (InsertPath::V021, InsertMethod::Paste) => {
                out.method = "pasted".into();
                plat::paste_text(text, true)
            }
            (InsertPath::New, m) if m != InsertMethod::Clipboard => {
                let (r, how) = plat::insert_text(text, &target, true);
                out.method = how.into();
                r
            }
            _ => {
                out.method = "clipboard".into();
                plat::copy_text(text)
            }
        };
        if let Err(e) = r {
            eprintln!("[e2e] insert failed: {e}");
        }
        out
    }
}

// ------------------------------------------------------------------ Linux

#[cfg(all(feature = "e2e", target_os = "linux"))]
mod imp {
    use super::common::{self, plat};
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::sync::mpsc::{channel, Receiver};

    /// The GTK field (scripts/e2e-field.py), driven over its stdin/stdout.
    pub struct Field {
        child: Child,
        stdin: ChildStdin,
        rx: Receiver<(Instant, String)>,
    }

    impl Field {
        pub fn open() -> Result<Field, String> {
            let script = std::env::var("HALO_E2E_FIELD").unwrap_or_else(|_| "scripts/e2e-field.py".into());
            let mut child = Command::new("python3").arg(&script).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| format!("field: {e}"))?;
            let stdin = child.stdin.take().unwrap();
            let out = child.stdout.take().unwrap();
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                for l in BufReader::new(out).lines() {
                    let Ok(l) = l else { break };
                    if tx.send((Instant::now(), l)).is_err() {
                        break;
                    }
                }
            });
            let mut f = Field { child, stdin, rx };
            f.wait_for(|l| l == "ready", 20_000).ok_or("the field window didn't come up")?;
            f.activate()?;
            Ok(f)
        }

        fn send(&mut self, c: &str) {
            let _ = writeln!(self.stdin, "{c}");
            let _ = self.stdin.flush();
        }

        fn wait_for(&mut self, pred: impl Fn(&str) -> bool, max_ms: u64) -> Option<(Instant, String)> {
            let end = Instant::now() + Duration::from_millis(max_ms);
            loop {
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return None;
                }
                match self.rx.recv_timeout(left) {
                    Ok((t, l)) if pred(&l) => return Some((t, l)),
                    Ok(_) => continue,
                    Err(_) => return None,
                }
            }
        }

        /// Bring the field's window to the front with the keyboard in it.
        fn activate(&mut self) -> Result<(), String> {
            let _ = Command::new("xdotool").args(["search", "--sync", "--name", "Halo e2e field", "windowactivate", "--sync"]).status();
            self.send("focus");
            self.wait_for(|l| l == "focused", 5000).ok_or("field didn't take focus")?;
            std::thread::sleep(Duration::from_millis(150));
            Ok(())
        }

        pub fn clear(&mut self) {
            // Drain stale lines, then empty the field.
            while self.rx.try_recv().is_ok() {}
            self.send("clear");
            let _ = self.wait_for(|l| l == "cleared", 5000);
            while self.rx.try_recv().is_ok() {}
        }

        fn text(&mut self) -> String {
            self.send("dump");
            self.wait_for(|l| l.starts_with("text "), 5000).and_then(|(_, l)| serde_json::from_str::<String>(&l[5..]).ok()).unwrap_or_default()
        }

        /// Wait until the field holds `n` characters; the time it got there.
        fn until_len(&mut self, n: usize, max_ms: u64) -> Option<Instant> {
            self.wait_for(|l| l.strip_prefix("len ").and_then(|x| x.parse::<usize>().ok()).map(|x| x >= n).unwrap_or(false), max_ms).map(|(t, _)| t)
        }

        fn finish(&mut self, text: &str, t: Instant, mut out: InsertTiming) -> InsertTiming {
            let n = text.chars().count();
            match self.until_len(n, 15_000) {
                Some(at) => out.visible_ms = at.duration_since(t).as_secs_f64() * 1000.0,
                None => out.visible_ms = f64::NAN,
            }
            let got = self.text();
            out.ok = got == text;
            if !out.ok {
                eprintln!("[e2e] field holds {:?}, wanted {:?}", got.chars().take(80).collect::<String>(), text.chars().take(80).collect::<String>());
            }
            // The paste path puts the user's clipboard back 0.7 s later; don't overlap the next take.
            std::thread::sleep(Duration::from_millis(if out.method == "pasted" { 800 } else { 50 }));
            out
        }

        /// The app's insert stage into the field; `pre` = focus looked up at release.
        pub fn insert(&mut self, text: &str, path: InsertPath, pre: Option<(halo_core::field::FocusInfo, f64)>) -> InsertTiming {
            let t = Instant::now();
            let mut out = common::insert_stage(text, path, pre);
            out.inject_ms = ms(t);
            self.finish(text, t, out)
        }

        /// Just the keys: XTest typing (`fast`: the v0.2.2 batched typing) or paste.
        pub fn raw(&mut self, text: &str, paste: bool, fast: bool) -> InsertTiming {
            self.clear();
            let t = Instant::now();
            let target = halo_core::field::classify(&plat::focus_info(), false);
            let r = match (paste, fast) {
                (true, false) => plat::paste_text(text, true),
                (true, true) => plat::paste_text_fast(text, true),
                (false, false) => plat::type_text(text, false),
                (false, true) => plat::type_text_fast(text, target.soft_newlines),
            };
            if let Err(e) = r {
                eprintln!("[e2e] raw insert failed: {e}");
            }
            let out = InsertTiming { inject_ms: ms(t), method: if paste { "pasted".into() } else { "typed".into() }, chars: text.chars().count(), ..Default::default() };
            self.finish(text, t, out)
        }

        pub fn focus_info() -> halo_core::field::FocusInfo {
            common::focus_info()
        }
    }

    impl Drop for Field {
        fn drop(&mut self) {
            let _ = self.child.kill();
        }
    }
}

// ------------------------------------------------------------------ Windows

#[cfg(all(feature = "e2e", windows))]
mod imp {
    use super::common::{self, plat};
    use super::*;
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::{keybd_event, SetFocus, KEYEVENTF_KEYUP, VK_MENU};
    use windows::Win32::UI::WindowsAndMessaging::*;

    /// A top-level multi-line EDIT window, pumped on its own thread.
    pub struct Field {
        hwnd: isize,
    }

    fn h(x: isize) -> HWND {
        HWND(x as *mut _)
    }

    impl Field {
        pub fn open() -> Result<Field, String> {
            let (tx, rx) = std::sync::mpsc::channel::<isize>();
            std::thread::spawn(move || unsafe {
                let inst = GetModuleHandleW(None).unwrap_or_default();
                let style = WINDOW_STYLE(WS_OVERLAPPEDWINDOW.0 | WS_VISIBLE.0 | WS_VSCROLL.0 | (ES_MULTILINE as u32) | (ES_AUTOVSCROLL as u32) | (ES_WANTRETURN as u32));
                let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!("Halo e2e field"), style, 80, 80, 900, 500, None, None, inst, None).unwrap_or_default();
                // No length limit (an EDIT stops at 30,000 characters by default).
                SendMessageW(hwnd, 0x00C5 /* EM_SETLIMITTEXT */, WPARAM(0), LPARAM(0));
                let _ = tx.send(hwnd.0 as isize);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            });
            let hwnd = rx.recv().map_err(|e| e.to_string())?;
            if hwnd == 0 {
                return Err("couldn't create the EDIT window".into());
            }
            let f = Field { hwnd };
            f.activate()?;
            Ok(f)
        }

        fn activate(&self) -> Result<(), String> {
            for _ in 0..20 {
                unsafe {
                    // Windows only lets the foreground process hand the foreground
                    // over; a (synthetic) Alt press lifts that lock (the usual trick).
                    keybd_event(VK_MENU.0 as u8, 0, Default::default(), 0);
                    keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, 0);
                    let fg = GetForegroundWindow();
                    let me = GetCurrentThreadId();
                    let other = GetWindowThreadProcessId(fg, None);
                    let target = GetWindowThreadProcessId(h(self.hwnd), None);
                    let _ = AttachThreadInput(me, other, true);
                    let _ = AttachThreadInput(target, other, true);
                    let _ = ShowWindow(h(self.hwnd), SW_RESTORE);
                    let _ = BringWindowToTop(h(self.hwnd));
                    let _ = SetForegroundWindow(h(self.hwnd));
                    let _ = SetFocus(h(self.hwnd));
                    let _ = AttachThreadInput(target, other, false);
                    let _ = AttachThreadInput(me, other, false);
                    std::thread::sleep(Duration::from_millis(150));
                    if GetForegroundWindow().0 as isize == self.hwnd {
                        return Ok(());
                    }
                }
            }
            Err("the field window couldn't come to the front".into())
        }

        fn len(&self) -> usize {
            unsafe { SendMessageW(h(self.hwnd), WM_GETTEXTLENGTH, WPARAM(0), LPARAM(0)).0 as usize }
        }

        fn text(&self) -> String {
            let n = self.len();
            let mut buf = vec![0u16; n + 1];
            let got = unsafe { SendMessageW(h(self.hwnd), WM_GETTEXT, WPARAM(buf.len()), LPARAM(buf.as_mut_ptr() as isize)).0 as usize };
            String::from_utf16_lossy(&buf[..got.min(n)])
        }

        pub fn clear(&mut self) {
            unsafe {
                let empty = [0u16];
                SendMessageW(h(self.hwnd), WM_SETTEXT, WPARAM(0), LPARAM(empty.as_ptr() as isize));
            }
            if unsafe { GetForegroundWindow().0 as isize } != self.hwnd {
                let _ = self.activate();
            }
        }

        fn finish(&self, text: &str, t: Instant, mut out: InsertTiming) -> InsertTiming {
            // UTF-16 length (what the EDIT counts).
            let n = text.encode_utf16().count();
            let end = Instant::now() + Duration::from_secs(15);
            loop {
                if self.len() >= n {
                    out.visible_ms = ms(t);
                    break;
                }
                if Instant::now() > end {
                    out.visible_ms = f64::NAN;
                    break;
                }
                std::thread::sleep(Duration::from_micros(500));
            }
            let got = self.text();
            out.ok = got == text;
            if !out.ok {
                eprintln!("[e2e] field holds {:?}, wanted {:?}", got.chars().take(80).collect::<String>(), text.chars().take(80).collect::<String>());
            }
            std::thread::sleep(Duration::from_millis(if out.method == "pasted" { 600 } else { 50 }));
            out
        }

        pub fn insert(&mut self, text: &str, path: InsertPath, pre: Option<(halo_core::field::FocusInfo, f64)>) -> InsertTiming {
            let t = Instant::now();
            let mut out = common::insert_stage(text, path, pre);
            out.inject_ms = ms(t);
            self.finish(text, t, out)
        }

        pub fn raw(&mut self, text: &str, paste: bool, fast: bool) -> InsertTiming {
            self.clear();
            let t = Instant::now();
            let r = match (paste, fast) {
                (true, false) => plat::paste_text(text, true),
                (true, true) => plat::paste_text_fast(text, true),
                (false, false) => plat::type_text(text, false),
                (false, true) => plat::type_text_fast(text, false),
            };
            if let Err(e) = r {
                eprintln!("[e2e] raw insert failed: {e}");
            }
            let out = InsertTiming { inject_ms: ms(t), method: if paste { "pasted".into() } else { "typed".into() }, chars: text.chars().count(), ..Default::default() };
            self.finish(text, t, out)
        }

        pub fn focus_info() -> halo_core::field::FocusInfo {
            common::focus_info()
        }
    }
}
