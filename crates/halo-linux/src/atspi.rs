//! What has keyboard focus, through AT-SPI (the Linux accessibility bus).
//!
//! Apps announce focus changes on the accessibility bus; this keeps the most
//! recent focused object and, when asked, reads its role, name, states and
//! attributes, the window title above it and the owning process. Everything is
//! best effort with short timeouts: when an app doesn't speak AT-SPI the answer
//! is simply "unknown" and Halo pastes.

use ashpd::zbus;
use futures_util::StreamExt;
use halo_core::field::AtspiFocus;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;
use zbus::{OwnedObjectPath, OwnedVariant as OwnedValue};

type Reply = std::sync::mpsc::Sender<Option<AtspiFocus>>;

static TX: OnceLock<mpsc::UnboundedSender<Reply>> = OnceLock::new();
static STATUS: Mutex<Option<String>> = Mutex::new(None);

/// None when AT-SPI is up; otherwise why it isn't.
pub fn status() -> Option<String> {
    STATUS.lock().unwrap().clone()
}

pub fn start() {
    let (tx, rx) = mpsc::unbounded_channel();
    if TX.set(tx).is_err() {
        return;
    }
    *STATUS.lock().unwrap() = Some("starting".into());
    let _ = std::thread::Builder::new().name("halo-atspi".into()).spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        rt.block_on(async move {
            if let Err(e) = run(rx).await {
                eprintln!("[halo] AT-SPI unavailable: {e}");
                *STATUS.lock().unwrap() = Some(e);
            }
        });
    });
}

/// The focused element, or None when nothing is known (or AT-SPI is slow).
pub fn focused() -> Option<AtspiFocus> {
    let tx = TX.get()?;
    let (rtx, rrx) = std::sync::mpsc::channel();
    tx.send(rtx).ok()?;
    rrx.recv_timeout(Duration::from_millis(450)).ok().flatten()
}

const DEST_BUS: &str = "org.a11y.Bus";
const ACC: &str = "org.a11y.atspi.Accessible";
const PROPS: &str = "org.freedesktop.DBus.Properties";

async fn run(mut rx: mpsc::UnboundedReceiver<Reply>) -> Result<(), String> {
    let session = zbus::Connection::session().await.map_err(|e| format!("no session bus: {e}"))?;
    // Ask apps to expose their accessibility trees (Chrome and Firefox look at this).
    let _ = session
        .call_method(Some(DEST_BUS), "/org/a11y/bus", Some(PROPS), "Set", &("org.a11y.Status", "IsEnabled", zbus::Variant::from(true)))
        .await;
    let reply = session.call_method(Some(DEST_BUS), "/org/a11y/bus", Some(DEST_BUS), "GetAddress", &()).await.map_err(|e| format!("no accessibility bus: {e}"))?;
    let addr: String = reply.body().deserialize().map_err(|e| e.to_string())?;
    let a11y = zbus::connection::Builder::address(addr.as_str()).build().await.map_err(|e| e.to_string())?;

    let rule = "type='signal',interface='org.a11y.atspi.Event.Object',member='StateChanged',arg0='focused'";
    let mut stream = zbus::MessageStream::for_match_rule(rule, &a11y, None).await.map_err(|e| e.to_string())?;
    register(&a11y).await;
    *STATUS.lock().unwrap() = None;

    let mut last: Option<(String, OwnedObjectPath)> = None;
    loop {
        tokio::select! {
            m = stream.next() => {
                let Some(Ok(msg)) = m else { continue };
                let h = msg.header();
                let (Some(sender), Some(path)) = (h.sender(), h.path()) else { continue };
                let gained = msg
                    .body()
                    .deserialize::<zbus::Structure>()
                    .ok()
                    .and_then(|s| s.fields().get(1).and_then(|v| i32::try_from(v).ok()))
                    .unwrap_or(0);
                if gained == 1 {
                    last = Some((sender.to_string(), path.to_owned().into()));
                }
            }
            r = rx.recv() => {
                let Some(reply) = r else { break };
                let mut info = match &last {
                    Some((bus, path)) => tokio::time::timeout(Duration::from_millis(400), describe(&a11y, bus, path)).await.ok().flatten(),
                    None => None,
                };
                // Nothing heard yet (focus was set before Halo started) or the
                // remembered object lost focus to an app that stays quiet:
                // look for the focused object in the active window.
                let stale = info.as_ref().map(|i| !i.has(halo_core::field::atspi_state::FOCUSED)).unwrap_or(true);
                if stale {
                    if let Ok(Some(found)) = tokio::time::timeout(Duration::from_millis(350), search_focused(&a11y)).await {
                        if let Some(d) = tokio::time::timeout(Duration::from_millis(300), describe(&a11y, &found.0, &found.1)).await.ok().flatten() {
                            last = Some(found);
                            info = Some(d);
                        }
                    }
                }
                let _ = reply.send(info);
            }
        }
    }
    Ok(())
}

const STATE_ACTIVE: u32 = 1;
const STATE_FOCUSED: u32 = 12;

fn has_state(states: &[u32], bit: u32) -> bool {
    states.get((bit / 32) as usize).map(|w| w & (1 << (bit % 32)) != 0).unwrap_or(false)
}

async fn children(c: &zbus::Connection, bus: &str, path: &str) -> Vec<(String, OwnedObjectPath)> {
    call(c, bus, path, ACC, "GetChildren", &()).await.unwrap_or_default()
}

/// Breadth-first search of the active window for the focused object.
async fn search_focused(c: &zbus::Connection) -> Option<(String, OwnedObjectPath)> {
    let apps = children(c, "org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root").await;
    let mut queue: std::collections::VecDeque<(String, OwnedObjectPath)> = Default::default();
    for (ab, ap) in apps {
        for (fb, fp) in children(c, &ab, ap.as_str()).await {
            let st: Vec<u32> = call(c, &fb, fp.as_str(), ACC, "GetState", &()).await.unwrap_or_default();
            if has_state(&st, STATE_ACTIVE) {
                queue.push_back((fb, fp));
            }
        }
    }
    let mut seen = 0;
    while let Some((b, p)) = queue.pop_front() {
        seen += 1;
        if seen > 800 {
            break;
        }
        let st: Vec<u32> = call(c, &b, p.as_str(), ACC, "GetState", &()).await.unwrap_or_default();
        if has_state(&st, STATE_FOCUSED) {
            return Some((b, p));
        }
        queue.extend(children(c, &b, p.as_str()).await);
    }
    None
}

async fn register(a11y: &zbus::Connection) {
    let reg = Some("org.a11y.atspi.Registry");
    let path = "/org/a11y/atspi/registry";
    let iface = Some("org.a11y.atspi.Registry");
    for ev in ["object:state-changed:focused", "focus:"] {
        // The signature changed over the years; try the newest first.
        if a11y.call_method(reg, path, iface, "RegisterEvent", &(ev, Vec::<String>::new(), "")).await.is_ok() {
            continue;
        }
        if a11y.call_method(reg, path, iface, "RegisterEvent", &(ev, Vec::<String>::new())).await.is_ok() {
            continue;
        }
        let _ = a11y.call_method(reg, path, iface, "RegisterEvent", &(ev,)).await;
    }
}

async fn call<B, R>(c: &zbus::Connection, bus: &str, path: &str, iface: &str, method: &str, body: &B) -> Option<R>
where
    B: serde::Serialize + zbus::wire::DynamicType,
    R: for<'d> serde::Deserialize<'d> + zbus::wire::Type,
{
    let m = c.call_method(Some(bus), path, Some(iface), method, body).await.ok()?;
    m.body().deserialize::<R>().ok()
}

async fn prop(c: &zbus::Connection, bus: &str, path: &str, name: &str) -> Option<OwnedValue> {
    call::<_, OwnedValue>(c, bus, path, PROPS, "Get", &(ACC, name)).await
}

async fn describe(c: &zbus::Connection, bus: &str, path: &OwnedObjectPath) -> Option<AtspiFocus> {
    let p = path.as_str();
    let role: String = call(c, bus, p, ACC, "GetRoleName", &()).await?;
    let role_id: u32 = call(c, bus, p, ACC, "GetRole", &()).await.unwrap_or(0);
    let states: Vec<u32> = call(c, bus, p, ACC, "GetState", &()).await.unwrap_or_default();
    let attrs: HashMap<String, String> = call(c, bus, p, ACC, "GetAttributes", &()).await.unwrap_or_default();
    let name = prop(c, bus, p, "Name").await.and_then(|v| String::try_from(v).ok()).unwrap_or_default();
    // Walk up to the window for its title.
    let mut frame_title = String::new();
    let mut cur = (bus.to_string(), path.clone());
    for _ in 0..40 {
        let Some(v) = prop(c, &cur.0, cur.1.as_str(), "Parent").await else { break };
        let Ok((pb, pp)) = <(String, OwnedObjectPath)>::try_from(v) else { break };
        if pp.as_str() == "/org/a11y/atspi/null" || pp.as_str() == "/org/a11y/atspi/accessible/root" {
            break;
        }
        let r: Option<String> = call(c, &pb, pp.as_str(), ACC, "GetRoleName", &()).await;
        if matches!(r.as_deref(), Some("frame") | Some("window") | Some("dialog")) {
            frame_title = prop(c, &pb, pp.as_str(), "Name").await.and_then(|v| String::try_from(v).ok()).unwrap_or_default();
            break;
        }
        cur = (pb, pp);
    }
    let pid: Option<u32> = call(c, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "GetConnectionUnixProcessID", &(bus,)).await;
    let exe = pid.map(crate::process_name).unwrap_or_default();
    let app_name = if exe.is_empty() {
        let app: Option<(String, OwnedObjectPath)> = call(c, bus, p, ACC, "GetApplication", &()).await;
        match app {
            Some((ab, ap)) => prop(c, &ab, ap.as_str(), "Name").await.and_then(|v| String::try_from(v).ok()).unwrap_or_default(),
            None => String::new(),
        }
    } else {
        String::new()
    };
    let w = |i: usize| states.get(i).copied().unwrap_or(0) as u64;
    let bits = w(0) | (w(1) << 32);
    Some(AtspiFocus { role, role_id, name, attrs: attrs.into_iter().collect(), states: bits, exe, app_name, frame_title })
}
