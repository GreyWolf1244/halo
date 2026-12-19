//! Clipboard save/restore with the raw Win32 API. Halo's paste path saves
//! every memory-backed format on the clipboard (text, HTML, images as DIB,
//! files, app formats), puts the dictation on it, presses Ctrl+V, then puts
//! everything back. Halo's own text is marked so Windows clipboard history
//! and cloud clipboard skip it.

use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};

const CF_UNICODETEXT: u32 = 13;
const CF_DIB: u32 = 8;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;

pub struct Saved(Vec<(u32, Vec<u8>)>);

struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn open() -> Result<Guard, String> {
    for _ in 0..20 {
        unsafe {
            if OpenClipboard(HWND::default()).is_ok() {
                return Ok(Guard);
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    Err("The clipboard is busy".into())
}

fn restorable(fmt: u32) -> bool {
    matches!(fmt, CF_UNICODETEXT | CF_DIB | CF_HDROP | CF_DIBV5) || fmt >= 0xC000
}

/// Copy every memory-backed format currently on the clipboard.
pub fn save() -> Saved {
    let mut out = Vec::new();
    let Ok(_g) = open() else { return Saved(out) };
    unsafe {
        let mut fmt = 0u32;
        loop {
            fmt = EnumClipboardFormats(fmt);
            if fmt == 0 {
                break;
            }
            if !restorable(fmt) {
                continue;
            }
            let Ok(h) = GetClipboardData(fmt) else { continue };
            let hg = HGLOBAL(h.0);
            let size = GlobalSize(hg);
            if size == 0 || size > 64 * 1024 * 1024 {
                continue;
            }
            let p = GlobalLock(hg) as *const u8;
            if p.is_null() {
                continue;
            }
            let bytes = std::slice::from_raw_parts(p, size).to_vec();
            let _ = GlobalUnlock(hg);
            out.push((fmt, bytes));
        }
    }
    Saved(out)
}

unsafe fn put(fmt: u32, bytes: &[u8]) -> bool {
    let Ok(hg) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else { return false };
    let p = GlobalLock(hg) as *mut u8;
    if p.is_null() {
        return false;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
    let _ = GlobalUnlock(hg);
    SetClipboardData(fmt, HANDLE(hg.0)).is_ok()
}

fn register(name: PCWSTR) -> u32 {
    unsafe { RegisterClipboardFormatW(name) }
}

/// Put plain text on the clipboard. `private` keeps it out of clipboard history.
pub fn set_text(text: &str, private: bool) -> Result<(), String> {
    let _g = open()?;
    unsafe {
        EmptyClipboard().map_err(|e| e.to_string())?;
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        wide.push(0);
        let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
        if !put(CF_UNICODETEXT, bytes) {
            return Err("Couldn't write to the clipboard".into());
        }
        if private {
            let ex = register(w!("ExcludeClipboardContentFromMonitorProcessing"));
            put(ex, &[0u8; 4]);
            let hist = register(w!("CanIncludeInClipboardHistory"));
            put(hist, &0u32.to_le_bytes());
            let cloud = register(w!("CanUploadToCloudClipboard"));
            put(cloud, &0u32.to_le_bytes());
        }
    }
    Ok(())
}

pub fn restore(saved: Saved) {
    let Ok(_g) = open() else { return };
    unsafe {
        let _ = EmptyClipboard();
        for (fmt, bytes) in &saved.0 {
            put(*fmt, bytes);
        }
    }
}

pub fn has_text() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT).is_ok() }
}
