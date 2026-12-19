//! Clipboard through arboard: Wayland data-control when the compositor has it
//! (KDE, wlroots), otherwise the X11 / XWayland selection. The clipboard object
//! is kept alive so Halo keeps serving what it copied.

use std::sync::Mutex;

static CLIP: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>) -> Result<T, String> {
    let mut g = CLIP.lock().unwrap();
    if g.is_none() {
        *g = Some(arboard::Clipboard::new().map_err(|e| format!("Clipboard unavailable: {e}"))?);
    }
    let r = f(g.as_mut().unwrap());
    if r.is_err() {
        *g = None;
    }
    r.map_err(|e| format!("Clipboard: {e}"))
}

pub fn get() -> Option<String> {
    with(|c| c.get_text()).ok()
}

/// `transient`: Halo's own paste; ask clipboard managers (Klipper) not to keep it.
pub fn set(text: &str, transient: bool) -> Result<(), String> {
    use arboard::SetExtLinux;
    with(|c| if transient { c.set().exclude_from_history().text(text.to_string()) } else { c.set_text(text.to_string()) })
}
