//! Wayland: everything that needs the desktop's permission goes through
//! xdg-desktop-portal, so every prompt is a system dialog.
//!
//! - GlobalShortcuts: the dictation key. The desktop shows its own dialog the
//!   first time (KDE: "Halo wants to register shortcuts"), the user can pick
//!   any key there, and it is remembered for Halo's app id.
//! - RemoteDesktop (keyboard only): lets Halo press Ctrl+V for you. Asked once;
//!   the restore token is saved so later launches don't ask again.

use crate::keymap::{self, PortalKeys};
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use ashpd::desktop::remote_desktop::{DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions};
use ashpd::desktop::{PersistMode, Session};
use futures_util::StreamExt;
use halo_win::HotkeyEvent;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

type Callback = Box<dyn Fn(HotkeyEvent) + Send + Sync>;
type Reply = std::sync::mpsc::Sender<Result<(), String>>;

pub const SHORTCUT_ID: &str = "dictate";
/// Suggested in the desktop's dialog; the user can change it there.
pub const PREFERRED_TRIGGER: &str = "CTRL+ALT+space";

enum Cmd {
    Keys(Vec<u32>, Reply),
    Configure(Reply),
    RequestInput(Reply),
}

static TX: OnceLock<mpsc::UnboundedSender<Cmd>> = OnceLock::new();
static LABEL: Mutex<Option<String>> = Mutex::new(None);
static HOTKEY_ERROR: Mutex<Option<String>> = Mutex::new(None);
static INPUT_ERROR: Mutex<Option<String>> = Mutex::new(None);
static INPUT_READY: AtomicBool = AtomicBool::new(false);
static RELEASES: AtomicBool = AtomicBool::new(false);
static CAN_CONFIGURE: AtomicBool = AtomicBool::new(false);
static SHORTCUTS_READY: AtomicBool = AtomicBool::new(false);

pub fn label() -> Option<String> {
    LABEL.lock().unwrap().clone()
}
pub fn hotkey_error() -> Option<String> {
    HOTKEY_ERROR.lock().unwrap().clone()
}
pub fn input_error() -> Option<String> {
    INPUT_ERROR.lock().unwrap().clone()
}
pub fn input_ready() -> bool {
    INPUT_READY.load(Ordering::SeqCst)
}
pub fn releases_work() -> bool {
    RELEASES.load(Ordering::SeqCst)
}
pub fn can_configure() -> bool {
    CAN_CONFIGURE.load(Ordering::SeqCst)
}
pub fn shortcuts_ready() -> bool {
    SHORTCUTS_READY.load(Ordering::SeqCst)
}

pub fn start(app_id: &str, data_dir: PathBuf, cb: Callback) -> Result<(), String> {
    let (tx, rx) = mpsc::unbounded_channel();
    TX.set(tx).map_err(|_| "Portal already started".to_string())?;
    let app_id = app_id.to_string();
    std::thread::Builder::new()
        .name("halo-portal".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    *HOTKEY_ERROR.lock().unwrap() = Some(format!("Couldn't start: {e}"));
                    return;
                }
            };
            rt.block_on(main(app_id, data_dir, cb, rx));
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn send(make: impl FnOnce(Reply) -> Cmd, timeout: Duration) -> Result<(), String> {
    let tx = TX.get().ok_or("The desktop portal isn't running")?;
    let (rtx, rrx) = std::sync::mpsc::channel();
    tx.send(make(rtx)).map_err(|_| "The desktop portal stopped".to_string())?;
    rrx.recv_timeout(timeout).map_err(|_| "The desktop didn't answer in time".to_string())?
}

/// Press Ctrl+V (Ctrl+Shift+V for terminals) through the RemoteDesktop portal.
pub fn paste_keys(terminal: bool) -> Result<(), String> {
    let mut syms = vec![keymap::XK_CONTROL_L];
    if terminal {
        syms.push(keymap::XK_SHIFT_L);
    }
    syms.push(keymap::XK_V);
    send(|r| Cmd::Keys(syms, r), Duration::from_secs(3))
}

/// Open the desktop's shortcut settings for Halo (portal v2), if it has them.
pub fn configure() -> Result<(), String> {
    send(Cmd::Configure, Duration::from_secs(10))
}

/// Ask again for permission to press keys (after the user said no).
pub fn request_input() -> Result<(), String> {
    send(Cmd::RequestInput, Duration::from_secs(600))
}

fn token_path(dir: &std::path::Path) -> PathBuf {
    dir.join("portal-remote-desktop.token")
}

struct Input {
    proxy: RemoteDesktop,
    session: Session<RemoteDesktop>,
}

async fn open_input(data_dir: &std::path::Path, use_token: bool) -> Result<Input, String> {
    let proxy = RemoteDesktop::new().await.map_err(|e| format!("Remote input isn't available on this desktop ({e})"))?;
    let session = proxy.create_session(Default::default()).await.map_err(|e| e.to_string())?;
    let token = if use_token { std::fs::read_to_string(token_path(data_dir)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) } else { None };
    let opts = SelectDevicesOptions::default().set_devices(DeviceType::KEYBOARD).set_persist_mode(PersistMode::ExplicitlyRevoked).set_restore_token(token.as_deref());
    proxy.select_devices(&session, opts).await.map_err(|e| e.to_string())?;
    let sel = proxy
        .start(&session, None, Default::default())
        .await
        .map_err(|e| e.to_string())?
        .response()
        .map_err(|e| match e {
            ashpd::Error::Response(_) => "You chose not to let Halo type for you".to_string(),
            e => e.to_string(),
        })?;
    if !sel.devices().contains(DeviceType::KEYBOARD) {
        return Err("Keyboard access wasn't granted".into());
    }
    if let Some(t) = sel.restore_token() {
        let _ = std::fs::write(token_path(data_dir), t);
    }
    Ok(Input { proxy, session })
}

async fn press(input: &Input, syms: &[u32]) -> Result<(), String> {
    for &s in syms {
        input.proxy.notify_keyboard_keysym(&input.session, s as i32, KeyState::Pressed, Default::default()).await.map_err(|e| e.to_string())?;
        tokio::time::sleep(Duration::from_millis(12)).await;
    }
    for &s in syms.iter().rev() {
        input.proxy.notify_keyboard_keysym(&input.session, s as i32, KeyState::Released, Default::default()).await.map_err(|e| e.to_string())?;
        tokio::time::sleep(Duration::from_millis(6)).await;
    }
    Ok(())
}

async fn main(app_id: String, data_dir: PathBuf, cb: Callback, mut rx: mpsc::UnboundedReceiver<Cmd>) {
    // Tell the portal which app we are (host apps have no sandbox id), so the
    // dialogs say "Halo" and the permissions stick to Halo.
    if let Ok(id) = ashpd::AppID::try_from(app_id.as_str()) {
        if let Err(e) = ashpd::register_host_app(id).await {
            eprintln!("[halo] portal registry: {e}");
        }
    }

    // ---- the dictation shortcut
    let mut keys = PortalKeys::default();
    let shortcuts = match bind_shortcut().await {
        Ok(v) => Some(v),
        Err(e) => {
            *HOTKEY_ERROR.lock().unwrap() = Some(e);
            None
        }
    };
    let (gs, gs_session) = match shortcuts {
        Some((gs, s)) => (Some(gs), Some(s)),
        None => (None, None),
    };
    let mut activated = match &gs {
        Some(g) => g.receive_activated().await.ok().map(|s| s.boxed()),
        None => None,
    };
    let mut deactivated = match &gs {
        Some(g) => g.receive_deactivated().await.ok().map(|s| s.boxed()),
        None => None,
    };
    let mut changed = match &gs {
        Some(g) => g.receive_shortcuts_changed().await.ok().map(|s| s.boxed()),
        None => None,
    };
    SHORTCUTS_READY.store(true, Ordering::SeqCst);
    cb(HotkeyEvent::Relabel);

    // ---- permission to press keys
    let mut input = match open_input(&data_dir, true).await {
        Ok(i) => {
            INPUT_READY.store(true, Ordering::SeqCst);
            Some(i)
        }
        Err(e) => {
            eprintln!("[halo] remote desktop: {e}");
            *INPUT_ERROR.lock().unwrap() = Some(e);
            None
        }
    };

    loop {
        tokio::select! {
            Some(a) = async { match activated.as_mut() { Some(s) => s.next().await, None => std::future::pending().await } } => {
                if a.shortcut_id() == SHORTCUT_ID {
                    for ev in keys.activated(Instant::now()) { cb(ev); }
                }
            }
            Some(d) = async { match deactivated.as_mut() { Some(s) => s.next().await, None => std::future::pending().await } } => {
                if d.shortcut_id() == SHORTCUT_ID {
                    for ev in keys.deactivated() { cb(ev); }
                    RELEASES.store(keys.releases_work(), Ordering::SeqCst);
                }
            }
            Some(c) = async { match changed.as_mut() { Some(s) => s.next().await, None => std::future::pending().await } } => {
                if let Some(s) = c.shortcuts().iter().find(|s| s.id() == SHORTCUT_ID) {
                    set_label(s.trigger_description());
                    cb(HotkeyEvent::Relabel);
                }
            }
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { break };
                match cmd {
                    Cmd::Keys(syms, reply) => {
                        let r = match &input {
                            Some(i) => press(i, &syms).await,
                            None => Err(input_error().unwrap_or_else(|| "Halo isn't allowed to type yet".into())),
                        };
                        let _ = reply.send(r);
                    }
                    Cmd::Configure(reply) => {
                        let r = match (&gs, &gs_session) {
                            (Some(g), Some(s)) if g.version() >= 2 => g.configure_shortcuts(s, None, Default::default()).await.map_err(|e| e.to_string()),
                            (Some(_), Some(_)) => Err("Change it in your system settings under Shortcuts (look for Halo)".into()),
                            _ => Err(hotkey_error().unwrap_or_else(|| "Global shortcuts aren't available".into())),
                        };
                        let _ = reply.send(r);
                    }
                    Cmd::RequestInput(reply) => {
                        input = None;
                        let r = match open_input(&data_dir, false).await {
                            Ok(i) => {
                                input = Some(i);
                                INPUT_READY.store(true, Ordering::SeqCst);
                                *INPUT_ERROR.lock().unwrap() = None;
                                Ok(())
                            }
                            Err(e) => {
                                INPUT_READY.store(false, Ordering::SeqCst);
                                *INPUT_ERROR.lock().unwrap() = Some(e.clone());
                                Err(e)
                            }
                        };
                        let _ = reply.send(r);
                    }
                }
            }
        }
    }
}

fn set_label(trigger: &str) {
    let t = trigger.trim();
    *LABEL.lock().unwrap() = Some(if t.is_empty() { "Not set".to_string() } else { pretty_trigger(t) });
}

/// "Ctrl+Alt+Space" style; KDE already describes it nicely, GNOME may send "<Control><Alt>space".
pub fn pretty_trigger(t: &str) -> String {
    if t.contains('<') {
        let mut parts = vec![];
        let mut rest = t;
        while let Some(i) = rest.find('<') {
            let j = rest[i..].find('>').map(|j| i + j).unwrap_or(rest.len() - 1);
            let m = &rest[i + 1..j];
            parts.push(match m.to_lowercase().as_str() {
                "control" | "primary" | "ctrl" => "Ctrl".to_string(),
                "alt" => "Alt".into(),
                "shift" => "Shift".into(),
                "super" | "logo" | "meta" => "Super".into(),
                o => o.to_string(),
            });
            rest = &rest[j + 1..];
        }
        let key = rest.trim();
        if !key.is_empty() {
            let mut c = key.chars();
            parts.push(c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default());
        }
        return parts.join("+");
    }
    t.to_string()
}

async fn bind_shortcut() -> Result<(GlobalShortcuts, Session<GlobalShortcuts>), String> {
    let gs = GlobalShortcuts::new().await.map_err(|e| format!("Your desktop doesn't let apps use a global key ({e}). Click the pill or use the tray to dictate."))?;
    CAN_CONFIGURE.store(gs.version() >= 2, Ordering::SeqCst);
    let session = gs.create_session(Default::default()).await.map_err(|e| e.to_string())?;
    // Already bound in an earlier run? Then the desktop remembers it and we
    // shouldn't ask again.
    let existing = match gs.list_shortcuts(&session, Default::default()).await {
        Ok(req) => req.response().ok().map(|r| r.shortcuts().to_vec()).unwrap_or_default(),
        Err(_) => vec![],
    };
    if let Some(s) = existing.iter().find(|s| s.id() == SHORTCUT_ID) {
        set_label(s.trigger_description());
    }
    let sc = NewShortcut::new(SHORTCUT_ID, "Dictate with Halo (hold to talk)").preferred_trigger(PREFERRED_TRIGGER);
    let req = gs.bind_shortcuts(&session, &[sc], None, Default::default()).await.map_err(|e| e.to_string())?;
    match req.response() {
        Ok(r) => {
            if let Some(s) = r.shortcuts().iter().find(|s| s.id() == SHORTCUT_ID) {
                set_label(s.trigger_description());
            } else if label().is_none() {
                set_label("");
            }
        }
        Err(ashpd::Error::Response(_)) => {
            if label().is_none() {
                return Err("You didn't set a dictation key. Press Change in Settings to pick one.".into());
            }
        }
        Err(e) => return Err(e.to_string()),
    }
    Ok((gs, session))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gnome_style_triggers() {
        assert_eq!(pretty_trigger("<Control><Alt>space"), "Ctrl+Alt+Space");
        assert_eq!(pretty_trigger("Ctrl+Alt+Space"), "Ctrl+Alt+Space");
    }
}
