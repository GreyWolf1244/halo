//! Uplink: Halo's in-app updates (Daniel's updater, same name and wording as
//! his Android apps: "Check uplink", "Incoming transmission", "Received").
//!
//! Built on tauri-plugin-updater. The manifest (latest.json) lives at a fixed
//! URL, the `uplink` release on GitHub (see tauri.conf.json and UPLINK.md);
//! every release replaces it. Downloads are checked against the minisign
//! public key in tauri.conf.json before anything is installed.
//!
//! - Checks at launch (after a short delay) and every few hours while
//!   "Check automatically" is on. A check never installs anything.
//! - Install is always one tap, and never runs during a dictation: it waits
//!   for the take to finish first.
//! - Windows: the NSIS installer runs in passive mode and starts Halo again.
//!   Linux AppImage: the file replaces itself in place, then Halo restarts.

use crate::AppState;
use serde::Serialize;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::{Update, UpdaterExt};

const FIRST_CHECK: Duration = Duration::from_secs(25);
const EVERY: Duration = Duration::from_secs(4 * 3600);

#[derive(Clone, Serialize, Default)]
pub struct Incoming {
    pub version: String,
    pub notes: String,
    pub date: Option<String>,
}

#[derive(Clone, Serialize)]
pub struct Status {
    pub current: String,
    pub auto: bool,
    /// "idle" | "checking" | "current" | "incoming" | "receiving" | "waiting" | "received" | "error"
    pub phase: String,
    pub incoming: Option<Incoming>,
    pub progress: Option<f64>,
    pub error: Option<String>,
    pub last_checked: Option<i64>,
    /// Version the user put off with "Later" (the notice stays hidden for it).
    pub skipped: String,
    /// Whether this copy can update itself (false for a dev build or an unpacked AppImage).
    pub supported: bool,
}

#[derive(Default)]
pub struct UplinkState {
    pub inner: Mutex<Inner>,
}

#[derive(Default)]
pub struct Inner {
    pub phase: String,
    pub update: Option<Update>,
    pub progress: Option<f64>,
    pub error: Option<String>,
    pub last_checked: Option<i64>,
}

fn supported() -> (bool, Option<String>) {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("APPIMAGE").is_none() {
            return (false, Some("Updates install when Halo runs from its AppImage.".into()));
        }
    }
    (true, None)
}

pub fn status(app: &AppHandle) -> Status {
    let st = app.state::<AppState>();
    let (auto, skipped) = {
        let s = st.settings.lock().unwrap();
        (s.uplink_auto, s.uplink_skip.clone())
    };
    let u = app.state::<UplinkState>();
    let g = u.inner.lock().unwrap();
    let (ok, _) = supported();
    Status {
        current: app.package_info().version.to_string(),
        auto,
        phase: if g.phase.is_empty() { "idle".into() } else { g.phase.clone() },
        incoming: g.update.as_ref().map(|up| Incoming {
            version: up.version.clone(),
            notes: up.body.clone().unwrap_or_default(),
            date: up.date.map(|d| d.to_string()),
        }),
        progress: g.progress,
        error: g.error.clone(),
        last_checked: g.last_checked,
        skipped,
        supported: ok,
    }
}

fn emit(app: &AppHandle) {
    let _ = app.emit("halo://uplink", status(app));
}

fn set_phase(app: &AppHandle, phase: &str, err: Option<String>) {
    {
        let u = app.state::<UplinkState>();
        let mut g = u.inner.lock().unwrap();
        g.phase = phase.into();
        g.error = err;
        if phase != "receiving" {
            g.progress = None;
        }
    }
    emit(app);
}

fn busy_installing(app: &AppHandle) -> bool {
    let u = app.state::<UplinkState>();
    let p = u.inner.lock().unwrap().phase.clone();
    matches!(p.as_str(), "receiving" | "waiting" | "received")
}

/// Ask the manifest whether there's a newer Halo. Never installs.
pub async fn check(app: &AppHandle) -> Status {
    if busy_installing(app) {
        return status(app);
    }
    set_phase(app, "checking", None);
    // Windows exits straight into the installer: let go of the single-instance
    // lock first so the relaunched Halo isn't turned away.
    let h = app.clone();
    let res = match app.updater_builder().on_before_exit(move || tauri_plugin_single_instance::destroy(&h)).build() {
        Ok(up) => up.check().await.map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    };
    {
        let u = app.state::<UplinkState>();
        let mut g = u.inner.lock().unwrap();
        g.last_checked = Some(crate::now_ms());
        match res {
            Ok(Some(up)) => {
                g.update = Some(up);
                g.phase = "incoming".into();
                g.error = None;
            }
            Ok(None) => {
                g.update = None;
                g.phase = "current".into();
                g.error = None;
            }
            Err(e) => {
                eprintln!("[halo] uplink check: {e}");
                g.phase = "error".into();
                g.error = Some(friendly(&e));
            }
        }
    }
    emit(app);
    status(app)
}

fn friendly(e: &str) -> String {
    let l = e.to_lowercase();
    if l.contains("dns") || l.contains("connect") || l.contains("network") || l.contains("timed out") || l.contains("request") {
        "No signal. Check your internet connection and try again.".into()
    } else if l.contains("signature") {
        "The download didn't pass the signature check, so it wasn't installed.".into()
    } else {
        format!("Couldn't reach the uplink ({e}).")
    }
}

fn dictating(app: &AppHandle) -> bool {
    let st = app.state::<AppState>();
    let in_take = st.session.lock().unwrap().is_some();
    in_take || st.busy.load(Ordering::SeqCst)
}

/// Download, verify, wait for any dictation to finish, install and relaunch.
pub async fn install(app: AppHandle) -> Result<(), String> {
    let (ok, why) = supported();
    if !ok {
        return Err(why.unwrap_or_default());
    }
    if busy_installing(&app) {
        return Ok(());
    }
    let update = {
        let u = app.state::<UplinkState>();
        let g = u.inner.lock().unwrap();
        g.update.clone()
    };
    let Some(update) = update else { return Err("No transmission to install. Check uplink first.".into()) };
    set_phase(&app, "receiving", None);
    let mut got: u64 = 0;
    let mut last_emit = std::time::Instant::now() - Duration::from_secs(1);
    let a2 = app.clone();
    let bytes = update
        .download(
            move |chunk, total| {
                got += chunk as u64;
                if let Some(t) = total.filter(|t| *t > 0) {
                    if last_emit.elapsed() > Duration::from_millis(150) {
                        last_emit = std::time::Instant::now();
                        a2.state::<UplinkState>().inner.lock().unwrap().progress = Some((got as f64 / t as f64).min(1.0));
                        emit(&a2);
                    }
                }
            },
            || {},
        )
        .await;
    let bytes = match bytes {
        Ok(b) => b,
        Err(e) => {
            let msg = friendly(&e.to_string());
            set_phase(&app, "incoming", Some(msg.clone()));
            return Err(msg);
        }
    };
    // Never install mid-take: wait for the current dictation to finish.
    if dictating(&app) {
        set_phase(&app, "waiting", None);
        while dictating(&app) {
            tokio_sleep(Duration::from_millis(250)).await;
        }
        // Give the text a moment to land in the field.
        tokio_sleep(Duration::from_millis(800)).await;
    }
    set_phase(&app, "received", None);
    tokio_sleep(Duration::from_millis(600)).await;
    // Windows: the installer takes over from here (this process exits and
    // the NSIS installer, in passive mode, starts the new Halo when done).
    if let Err(e) = update.install(bytes) {
        let msg = format!("Install failed: {e}");
        eprintln!("[halo] uplink install: {e}");
        set_phase(&app, "incoming", Some(msg.clone()));
        return Err(msg);
    }
    // Linux AppImage: the file on disk is the new version now; start it.
    app.restart();
}

async fn tokio_sleep(d: Duration) {
    tokio::time::sleep(d).await;
}

/// Launch check, then every few hours while "Check automatically" is on.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio_sleep(FIRST_CHECK).await;
        loop {
            let auto = app.state::<AppState>().settings.lock().unwrap().uplink_auto;
            let (ok, _) = supported();
            if auto && ok && std::env::var_os("HALO_NO_UPLINK").is_none() {
                check(&app).await;
            }
            tokio_sleep(EVERY).await;
        }
    });
}

// ------------------------------------------------------------------ commands

#[tauri::command(rename_all = "snake_case")]
pub fn uplink_status(app: AppHandle) -> Status {
    status(&app)
}

#[tauri::command(rename_all = "snake_case")]
pub async fn uplink_check(app: AppHandle) -> Status {
    check(&app).await
}

#[tauri::command(rename_all = "snake_case")]
pub async fn uplink_install(app: AppHandle) -> Result<(), String> {
    install(app).await
}

/// "Later": hide the notice for this version (Settings still shows it).
#[tauri::command(rename_all = "snake_case")]
pub fn uplink_later(app: AppHandle, st: State<'_, AppState>, version: String) {
    {
        let mut s = st.settings.lock().unwrap();
        s.uplink_skip = version;
        let _ = s.save(&st.settings_path);
    }
    emit(&app);
}
