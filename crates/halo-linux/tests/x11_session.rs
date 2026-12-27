//! Runs against a real X server (CI: `xvfb-run`). Skipped unless HALO_X11_TESTS=1.
//! Checks the hold-to-talk grab, XTest typing (including a character the
//! layout lacks), the paste chord and the clipboard.

#![cfg(target_os = "linux")]

use halo_linux::HotkeyEvent;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;

fn enabled() -> bool {
    std::env::var("HALO_X11_TESTS").ok().as_deref() == Some("1")
}

fn keysym_of(conn: &impl Connection, kc: u8, shift: bool) -> u32 {
    let setup = conn.setup();
    let r = conn.get_keyboard_mapping(kc, 1).unwrap().reply().unwrap();
    let _ = setup;
    let per = r.keysyms_per_keycode as usize;
    let syms = &r.keysyms[..per];
    let lvl = if shift && per > 1 && syms[1] != 0 { syms[1] } else { syms[0] };
    // Lowercase letter with Shift -> uppercase
    if shift && (0x61..=0x7a).contains(&lvl) && (per < 2 || syms[1] == 0 || syms[1] == syms[0]) {
        return lvl - 0x20;
    }
    lvl
}

#[test]
fn x11_everything() {
    if !enabled() {
        eprintln!("skipped: set HALO_X11_TESTS=1 with an X server");
        return;
    }
    std::env::remove_var("WAYLAND_DISPLAY");
    std::env::set_var("XDG_SESSION_TYPE", "x11");

    // ---- hold-to-talk key: Right Alt (keycode 108)
    let (tx, rx) = mpsc::channel::<HotkeyEvent>();
    let tx = std::sync::Mutex::new(tx);
    halo_linux::set_hotkey(0xA5, 0);
    halo_linux::start_hook(Box::new(move |e| {
        let _ = tx.lock().unwrap().send(e);
    }))
    .expect("grab Right Alt");
    let (conn, screen) = x11rb::connect(None).unwrap();
    let root = conn.setup().roots[screen].root;
    std::thread::sleep(Duration::from_millis(200));
    conn.xtest_fake_input(KEY_PRESS_EVENT, 108, x11rb::CURRENT_TIME, root, 0, 0, 0).unwrap();
    conn.flush().unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), HotkeyEvent::Down);
    std::thread::sleep(Duration::from_millis(300));
    conn.xtest_fake_input(KEY_RELEASE_EVENT, 108, x11rb::CURRENT_TIME, root, 0, 0, 0).unwrap();
    conn.flush().unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), HotkeyEvent::Up);
    // Esc cancels only while dictating.
    halo_linux::set_active(true);
    std::thread::sleep(Duration::from_millis(100));
    conn.xtest_fake_input(KEY_PRESS_EVENT, 9, x11rb::CURRENT_TIME, root, 0, 0, 0).unwrap();
    conn.xtest_fake_input(KEY_RELEASE_EVENT, 9, x11rb::CURRENT_TIME, root, 0, 0, 0).unwrap();
    conn.flush().unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), HotkeyEvent::Cancel);
    halo_linux::set_active(false);
    // Capture a new key: F9 (keycode 75).
    halo_linux::set_capture(true);
    std::thread::sleep(Duration::from_millis(100));
    conn.xtest_fake_input(KEY_PRESS_EVENT, 75, x11rb::CURRENT_TIME, root, 0, 0, 0).unwrap();
    conn.xtest_fake_input(KEY_RELEASE_EVENT, 75, x11rb::CURRENT_TIME, root, 0, 0, 0).unwrap();
    conn.flush().unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), HotkeyEvent::Captured { vk: 0x78, mods: 0 });
    assert!(!halo_linux::is_capturing());
    // Esc while recording cancels it (and isn't recorded as the key).
    halo_linux::set_capture(true);
    std::thread::sleep(Duration::from_millis(100));
    conn.xtest_fake_input(KEY_PRESS_EVENT, 9, x11rb::CURRENT_TIME, root, 0, 0, 0).unwrap();
    conn.xtest_fake_input(KEY_RELEASE_EVENT, 9, x11rb::CURRENT_TIME, root, 0, 0, 0).unwrap();
    conn.flush().unwrap();
    assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), HotkeyEvent::CaptureCancelled);
    assert!(!halo_linux::is_capturing());

    // ---- typing into a focused window
    let win = conn.generate_id().unwrap();
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        win,
        root,
        0,
        0,
        200,
        100,
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new().event_mask(EventMask::KEY_PRESS | EventMask::KEY_RELEASE | EventMask::EXPOSURE),
    )
    .unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    conn.set_input_focus(InputFocus::POINTER_ROOT, win, x11rb::CURRENT_TIME).unwrap();
    conn.flush().unwrap();
    std::thread::sleep(Duration::from_millis(100));

    let text = "Hi, Halo é—ok";
    let typer = std::thread::spawn(move || halo_linux::type_text(text, false));
    let mut got = String::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && got.chars().count() < text.chars().count() {
        match conn.poll_for_event().unwrap() {
            Some(Event::KeyPress(e)) => {
                let shift = u16::from(e.state) & u16::from(KeyButMask::SHIFT) != 0;
                let sym = keysym_of(&conn, e.detail, shift);
                if (0xffe1..=0xffee).contains(&sym) {
                    continue; // modifiers
                }
                let c = if sym >= 0x0100_0000 { char::from_u32(sym - 0x0100_0000) } else { char::from_u32(sym) };
                if let Some(c) = c {
                    got.push(c);
                }
            }
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    typer.join().unwrap().expect("type_text");
    assert_eq!(got, text);

    // ---- v0.2.2 fast typing (no wait per character): same keys, same order, Shift right.
    let text = "Fast Typing: Halo's 2nd TEST, é ok?";
    let typer = std::thread::spawn(move || halo_linux::type_text_fast(text, false));
    let mut got = String::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && got.chars().count() < text.chars().count() {
        match conn.poll_for_event().unwrap() {
            Some(Event::KeyPress(e)) => {
                let shift = u16::from(e.state) & u16::from(KeyButMask::SHIFT) != 0;
                let sym = keysym_of(&conn, e.detail, shift);
                if (0xffe1..=0xffee).contains(&sym) {
                    continue;
                }
                let c = if sym >= 0x0100_0000 { char::from_u32(sym - 0x0100_0000) } else { char::from_u32(sym) };
                if let Some(c) = c {
                    got.push(c);
                }
            }
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    typer.join().unwrap().expect("type_text_fast");
    assert_eq!(got, text);

    // ---- paste: clipboard holds the text, Ctrl+V is pressed, the old clipboard comes back.
    halo_linux::copy_text("old clipboard").unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let paster = std::thread::spawn(|| halo_linux::paste_text("pasted words", true));
    let mut saw_ctrl_v = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !saw_ctrl_v {
        if let Some(Event::KeyPress(e)) = conn.poll_for_event().unwrap() {
            let ctrl = u16::from(e.state) & u16::from(KeyButMask::CONTROL) != 0;
            if ctrl && keysym_of(&conn, e.detail, false) == 0x76 {
                saw_ctrl_v = true;
            }
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    paster.join().unwrap().expect("paste_text");
    assert!(saw_ctrl_v, "Ctrl+V was pressed");
    let mut other = arboard::Clipboard::new().unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(other.get_text().unwrap(), "old clipboard", "clipboard restored");

    // ---- v0.2.2 fast paste: Ctrl+V with no pauses, the old clipboard still comes back.
    let paster = std::thread::spawn(|| halo_linux::paste_text_fast("fast pasted words", true));
    let mut saw_ctrl_v = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !saw_ctrl_v {
        if let Some(Event::KeyPress(e)) = conn.poll_for_event().unwrap() {
            let ctrl = u16::from(e.state) & u16::from(KeyButMask::CONTROL) != 0;
            if ctrl && keysym_of(&conn, e.detail, false) == 0x76 {
                saw_ctrl_v = true;
            }
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    paster.join().unwrap().expect("paste_text_fast");
    assert!(saw_ctrl_v, "fast paste: Ctrl+V was pressed");
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(other.get_text().unwrap(), "old clipboard", "fast paste: clipboard restored");

    // ---- focus info from the active window (no window manager: may be unknown)
    let f = halo_linux::focus_info();
    assert!(!f.exe.is_empty());
}
