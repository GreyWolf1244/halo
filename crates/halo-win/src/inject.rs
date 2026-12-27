//! Inserting text: Unicode typing with SendInput, or clipboard + Ctrl+V
//! (with the previous clipboard put back) for Google Docs, rich editors and long text.

use crate::{clipboard, INJECT_MAGIC};
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, VIRTUAL_KEY,
    VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RETURN, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_TAB,
};

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: INJECT_MAGIC },
        },
    }
}

fn unit(u: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: u,
                dwFlags: if up { KEYEVENTF_UNICODE | KEYEVENTF_KEYUP } else { KEYEVENTF_UNICODE },
                time: 0,
                dwExtraInfo: INJECT_MAGIC,
            },
        },
    }
}

fn send(inputs: &[INPUT]) -> Result<(), String> {
    if inputs.is_empty() {
        return Ok(());
    }
    let n = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    if n as usize != inputs.len() {
        return Err("Windows blocked the typed text (the target app may be running as administrator)".into());
    }
    Ok(())
}

/// Wait (up to `max_ms`) until the user has let go of Ctrl/Alt/Shift/Win, so
/// typed characters don't turn into shortcuts.
pub fn wait_modifiers_released(max_ms: u64) {
    let keys = [VK_LCONTROL, VK_RCONTROL, VK_LMENU, VK_RMENU, VK_LSHIFT, VK_RSHIFT, VK_LWIN, VK_RWIN];
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(max_ms) {
        let held = keys.iter().any(|k| unsafe { (GetAsyncKeyState(k.0 as i32) as u16 & 0x8000) != 0 });
        if !held {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Type text as Unicode keystrokes. Newlines become Enter (Shift+Enter in chat apps).
pub fn type_text(text: &str, soft_newlines: bool) -> Result<(), String> {
    let mut batch: Vec<INPUT> = Vec::with_capacity(128);
    let flush = |b: &mut Vec<INPUT>| -> Result<(), String> {
        send(b)?;
        b.clear();
        std::thread::sleep(Duration::from_millis(4));
        Ok(())
    };
    for c in text.chars() {
        match c {
            '\r' => {}
            '\n' => {
                if soft_newlines {
                    batch.push(key(VK_SHIFT, false));
                }
                batch.push(key(VK_RETURN, false));
                batch.push(key(VK_RETURN, true));
                if soft_newlines {
                    batch.push(key(VK_SHIFT, true));
                }
            }
            '\t' => {
                batch.push(key(VK_TAB, false));
                batch.push(key(VK_TAB, true));
            }
            _ => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    batch.push(unit(*u, false));
                    batch.push(unit(*u, true));
                }
            }
        }
        if batch.len() >= 96 {
            flush(&mut batch)?;
        }
    }
    flush(&mut batch)
}

/// v0.2.2 typing: the whole text in as few SendInput calls as possible
/// (Windows queues them in order), no sleeps between batches.
pub fn type_text_fast(text: &str, soft_newlines: bool) -> Result<(), String> {
    let mut batch: Vec<INPUT> = Vec::with_capacity(text.len() * 2 + 8);
    for c in text.chars() {
        match c {
            '\r' => {}
            '\n' => {
                if soft_newlines {
                    batch.push(key(VK_SHIFT, false));
                }
                batch.push(key(VK_RETURN, false));
                batch.push(key(VK_RETURN, true));
                if soft_newlines {
                    batch.push(key(VK_SHIFT, true));
                }
            }
            '\t' => {
                batch.push(key(VK_TAB, false));
                batch.push(key(VK_TAB, true));
            }
            _ => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    batch.push(unit(*u, false));
                    batch.push(unit(*u, true));
                }
            }
        }
    }
    for chunk in batch.chunks(1000) {
        send(chunk)?;
    }
    Ok(())
}

/// v0.2.2 paste: Ctrl+V 10 ms after the clipboard is set, and the old
/// clipboard comes back on a thread (the text is already in by then).
pub fn paste_text_fast(text: &str, restore: bool) -> Result<(), String> {
    let saved = if restore { Some(clipboard::save()) } else { None };
    clipboard::set_text(text, true)?;
    std::thread::sleep(Duration::from_millis(10));
    let v = VIRTUAL_KEY(b'V' as u16);
    send(&[key(VK_CONTROL, false), key(v, false), key(v, true), key(VK_CONTROL, true)])?;
    if let Some(saved) = saved {
        std::thread::spawn(move || {
            // Give the target (Docs especially) time to read the clipboard first.
            std::thread::sleep(Duration::from_millis(450));
            clipboard::restore(saved);
        });
    }
    Ok(())
}

/// v0.2.2 insert: the way `halo_core::field::insert_plan` picks for this
/// field and text. Returns what was done ("typed" / "pasted").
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

/// Paste through the clipboard, then restore what was there before.
pub fn paste_text(text: &str, restore: bool) -> Result<(), String> {
    let saved = if restore { Some(clipboard::save()) } else { None };
    clipboard::set_text(text, true)?;
    std::thread::sleep(Duration::from_millis(30));
    let v = VIRTUAL_KEY(b'V' as u16);
    send(&[key(VK_CONTROL, false), key(v, false), key(v, true), key(VK_CONTROL, true)])?;
    if let Some(saved) = saved {
        // Give the target (Docs especially) time to read the clipboard first.
        std::thread::sleep(Duration::from_millis(450));
        clipboard::restore(saved);
    }
    Ok(())
}

/// Leave text on the clipboard (fallback when there's nowhere to type).
pub fn copy_text(text: &str) -> Result<(), String> {
    let _ = clipboard::has_text();
    clipboard::set_text(text, false)
}
