pub use halo_engine::audio;
mod commands;
mod db;
#[cfg(target_os = "linux")]
mod focus;
pub use halo_engine::llm;
mod models;
mod overlay;
mod pipeline;
mod platform;
mod settings;
pub use halo_engine::speaker;
pub use halo_engine::stt;
mod tray;
mod uplink;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};

pub struct Enroll {
    pub rec: Option<audio::Recorder>,
    pub stop: Option<Arc<AtomicBool>>,
    pub embs: Vec<Vec<f32>>,
    pub secs: f64,
}

pub struct AppState {
    pub data_dir: PathBuf,
    pub models_dir: PathBuf,
    /// Silero VAD (bundled, written next to the models): the canonical quiet tail and Tachys.
    pub vad_model: Option<PathBuf>,
    pub audio_dir: PathBuf,
    pub settings_path: PathBuf,
    pub settings: Mutex<settings::Settings>,
    pub db: Mutex<db::Db>,
    pub stt: Arc<stt::Stt>,
    pub spk: Arc<speaker::SpeakerId>,
    pub llm: Arc<llm::Llm>,
    pub session: Mutex<Option<pipeline::Session>>,
    pub busy: AtomicBool,
    pub enroll: Mutex<Enroll>,
    pub mic_test: Mutex<Option<(audio::Recorder, Arc<AtomicBool>)>>,
    pub dl_queue: Mutex<std::collections::VecDeque<&'static str>>,
    pub dl_current: Mutex<Option<&'static str>>,
    pub dl_cancel: Arc<AtomicBool>,
    pub overlay: overlay::OverlayState,
    pub hook_error: Mutex<Option<String>>,
    pub last_latency: Mutex<db::Latency>,
    /// Hardware tier: from CPU/memory at launch, refined by the warm-up timings.
    pub tier: Mutex<halo_engine::hw::Tier>,
    /// What the warm-up measured (speech model real-time factor, LLM speed), for Settings > Models.
    pub hw_measured: Mutex<serde_json::Value>,
    /// Hotkey events from the hook and from the page, handled in order on one thread.
    pub key_tx: Mutex<Option<std::sync::mpsc::Sender<(platform::HotkeyEvent, pipeline::KeySource)>>>,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Local (day since epoch, hour) for a unix-ms timestamp.
pub fn local_day_hour(ts_ms: i64) -> (i64, u8) {
    use chrono::{Offset, TimeZone};
    let off = chrono::Local.timestamp_millis_opt(ts_ms).single().map(|d| d.offset().fix().local_minus_utc() as i64).unwrap_or(0);
    let secs = ts_ms.div_euclid(1000) + off;
    (secs.div_euclid(86_400), (secs.rem_euclid(86_400) / 3600) as u8)
}

pub fn show_main(app: &AppHandle, page: Option<&str>) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        // On Linux set_focus() does nothing until the show has gone through,
        // and xfwm4 & co. ignore focus requests without a timestamp.
        #[cfg(target_os = "linux")]
        focus::activate(app, "main");
    }
    if let Some(p) = page {
        let _ = app.emit_to("main", "halo://navigate", p);
    }
}

pub fn toggle_pause(app: &AppHandle) -> bool {
    let st = app.state::<AppState>();
    let mut s = st.settings.lock().unwrap();
    s.paused = !s.paused;
    let _ = s.save(&st.settings_path);
    if s.paused {
        platform::set_hotkey(0, 0);
    } else {
        platform::set_hotkey(s.hotkey_vk, s.hotkey_mods);
    }
    let paused = s.paused;
    let v = serde_json::to_value(&*s).unwrap_or_default();
    drop(s);
    tray::set_paused(app, paused);
    let _ = app.emit("halo://settings", v);
    paused
}

/// Load whatever models are on disk in the background so the first dictation
/// is quick: all three side by side (v0.1.6 loaded them one after another),
/// with a warm-up decode for the speech model and the LLM's fixed prompt
/// evaluated. A dictation started meanwhile records at once and its release
/// waits only for what it needs.
pub fn warm(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let st = app.state::<AppState>();
        let size = st.settings.lock().unwrap().llm_size.clone();
        let cleanup_on = st.settings.lock().unwrap().layers.cleanup;
        let (stt_ok, spk_ok) = (models::is_ready(&st.models_dir, &models::STT), models::is_ready(&st.models_dir, &models::SPEAKER));
        // Speed mode (auto on a weak machine) never calls the cleanup model, so
        // don't spend memory and CPU loading it at launch.
        let speed = st.settings.lock().unwrap().speed.clone();
        let wants_llm = halo_engine::hw::Mode::resolve(&speed, *st.tier.lock().unwrap()).llm();
        let llm_ok = cleanup_on && wants_llm && models::is_ready(&st.models_dir, models::llm_for(&size));
        let (stt, spk, llm) = (st.stt.clone(), st.spk.clone(), st.llm.clone());
        std::thread::scope(|sc| {
            if stt_ok {
                sc.spawn(|| {
                    if let Err(e) = stt.warm() {
                        eprintln!("[halo] stt warm-up: {e}");
                    }
                });
            }
            if spk_ok {
                sc.spawn(|| {
                    let _ = spk.ensure_loaded();
                });
            }
            if llm_ok {
                sc.spawn(|| {
                    if let Err(e) = llm.warm_up() {
                        eprintln!("[halo] llm warm-up: {e}");
                    }
                });
            }
        });
        // Hardware check (v0.1.9): cores and memory, plus the warm-up's own
        // timings (speech-model warm-up decode, the LLM's prompt evaluation),
        // so it costs nothing extra. Real dictations refine it (pipeline.rs).
        // A weak machine gets the Low tier, which "auto" makes Speed.
        let rtf = if stt_ok { halo_engine::hw::stt_rtf(&stt) } else { None };
        let calib = if llm_ok { llm.calib() } else { None };
        let hw = halo_engine::hw::detect();
        let tier = hw.tier(rtf, calib.map(|c| c.prompt_ms_per_token));
        set_tier(&st, tier);
        *st.hw_measured.lock().unwrap() = serde_json::json!({ "stt_rtf": rtf, "llm": calib, "hw": hw, "tier": tier });
        eprintln!("[halo] hardware: {hw:?}, speech model {rtf:?}x real time, llm {calib:?} -> tier {tier:?}");
        // The check moved "auto" off Speed (a faster machine than its cores
        // suggested): load the cleanup model now rather than on a dictation.
        if !wants_llm && cleanup_on && halo_engine::hw::Mode::resolve(&speed, tier).llm() && models::is_ready(&st.models_dir, models::llm_for(&size)) {
            if let Err(e) = llm.warm_up() {
                eprintln!("[halo] llm warm-up: {e}");
            }
        }
        let _ = app.emit("halo://models-changed", ());
    });
}

/// Record the hardware tier and save it (with the hardware it belongs to) for
/// the next launch.
pub fn set_tier(st: &AppState, tier: halo_engine::hw::Tier) {
    *st.tier.lock().unwrap() = tier;
    let sig = halo_engine::hw::detect().sig();
    let mut s = st.settings.lock().unwrap();
    if s.hw_tier != tier.as_str() || s.hw_sig != sig {
        s.hw_tier = tier.as_str().into();
        s.hw_sig = sig;
        let _ = s.save(&st.settings_path);
    }
}

fn prune(st: &AppState) {
    let s = st.settings.lock().unwrap().clone();
    let db = st.db.lock().unwrap();
    if s.history_days > 0 {
        for id in db.prune(now_ms() - s.history_days as i64 * 86_400_000) {
            let _ = std::fs::remove_file(st.audio_dir.join(format!("{id}.wav")));
        }
    }
    let audio_days = if s.keep_audio { s.audio_days.max(1) } else { 0 };
    for id in db.audio_before(now_ms() - audio_days as i64 * 86_400_000) {
        let _ = std::fs::remove_file(st.audio_dir.join(format!("{id}.wav")));
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    platform::prepare();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app, None)))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, Some(vec!["--minimized"])))
        .setup(|app| {
            let base = app.path().app_data_dir().unwrap_or_else(|_| std::env::temp_dir().join("halo"));
            let models_dir = base.join("models");
            let audio_dir = base.join("audio");
            let _ = std::fs::create_dir_all(&models_dir);
            let _ = std::fs::create_dir_all(&audio_dir);
            let settings_path = base.join("settings.json");
            let settings = settings::Settings::load(&settings_path);
            let db = db::Db::open(&base.join("halo.db")).map_err(|e| format!("Couldn't open the history database: {e}"))?;
            let llm_path = models::dest_path(&models_dir, models::llm_for(&settings.llm_size));
            let state = AppState {
                stt: Arc::new(stt::Stt::new(&models::dest_path(&models_dir, &models::STT))),
                spk: Arc::new(speaker::SpeakerId::new(&models::dest_path(&models_dir, &models::SPEAKER))),
                llm: Arc::new(llm::Llm::new(llm_path)),
                data_dir: base.clone(),
                vad_model: halo_engine::vad::model_path(&models_dir).map_err(|e| eprintln!("[halo] vad model: {e}")).ok(),
                models_dir,
                audio_dir,
                settings_path,
                settings: Mutex::new(settings.clone()),
                db: Mutex::new(db),
                session: Mutex::new(None),
                busy: AtomicBool::new(false),
                enroll: Mutex::new(Enroll { rec: None, stop: None, embs: vec![], secs: 0.0 }),
                mic_test: Mutex::new(None),
                dl_queue: Mutex::new(Default::default()),
                dl_current: Mutex::new(None),
                dl_cancel: Arc::new(AtomicBool::new(false)),
                overlay: overlay::OverlayState::default(),
                hook_error: Mutex::new(None),
                last_latency: Mutex::new(db::Latency::default()),
                tier: Mutex::new(halo_engine::hw::detect().launch_tier(&settings.hw_tier, &settings.hw_sig)),
                hw_measured: Mutex::new(serde_json::Value::Null),
                key_tx: Mutex::new(None),
            };
            state.overlay.locked.store(settings.pill_locked, Ordering::SeqCst);
            prune(&state);
            app.manage(state);
            app.manage(uplink::UplinkState::default());
            let handle = app.handle().clone();

            // Global hold-to-talk key.
            platform::init(&base);
            let (tx, rx) = std::sync::mpsc::channel::<(platform::HotkeyEvent, pipeline::KeySource)>();
            *app.state::<AppState>().key_tx.lock().unwrap() = Some(tx.clone());
            let tx = Mutex::new(tx);
            if settings.paused {
                platform::set_hotkey(0, 0);
            } else {
                platform::set_hotkey(settings.hotkey_vk, settings.hotkey_mods);
            }
            let res = platform::start_hook(Box::new(move |ev| {
                let _ = tx.lock().unwrap().send((ev, pipeline::KeySource::Hook));
            }));
            if settings.paused {
                platform::set_hotkey(0, 0);
            } else {
                platform::set_hotkey(settings.hotkey_vk, settings.hotkey_mods);
            }
            if let Err(e) = res {
                *app.state::<AppState>().hook_error.lock().unwrap() = Some(e);
            }
            {
                let h = handle.clone();
                std::thread::Builder::new()
                    .name("halo-hotkey-events".into())
                    .spawn(move || {
                        while let Ok((ev, src)) = rx.recv() {
                            pipeline::on_key_event(&h, ev, src);
                        }
                    })
                    .ok();
            }

            if let Err(e) = tray::build(&handle) {
                eprintln!("[halo] tray: {e}");
            }
            if settings.paused {
                tray::set_paused(&handle, true);
            }
            // The main window goes up first so it is the window the launch
            // (and the desktop's startup notification) belongs to; the pill
            // comes after and never takes the keyboard.
            let minimized = std::env::args().any(|a| a == "--minimized");
            if !minimized {
                show_main(&handle, None);
            }
            if let Err(e) = overlay::ensure(&handle) {
                eprintln!("[halo] overlay: {e}");
            }
            overlay::start_hit_test(handle.clone());
            warm(&handle);
            // Uplink: check for a new Halo shortly after launch, then every few hours.
            uplink::start(&handle);
            // For screenshots / smoke tests: open a page once the UI is up.
            if let Ok(page) = std::env::var("HALO_START_PAGE") {
                if !page.is_empty() {
                    let h = handle.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_secs(6));
                        let _ = h.emit_to("main", "halo://navigate", page);
                    });
                }
            }
            Ok(())
        })
        .on_window_event(|w, e| match e {
            WindowEvent::CloseRequested { api, .. } if w.label() == "main" => {
                api.prevent_close();
                let _ = w.hide();
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::window_minimize,
            commands::window_toggle_maximize,
            commands::window_close,
            commands::app_quit,
            commands::settings_get,
            commands::settings_set,
            commands::hotkey_capture,
            commands::hotkey_record,
            commands::dictation_key,
            commands::debug_log,
            commands::pause_toggle,
            commands::hotkey_configure,
            commands::input_permission_request,
            commands::home_data,
            commands::stats,
            commands::history_list,
            commands::history_apps,
            commands::history_get,
            commands::history_delete,
            commands::history_clear,
            commands::history_reinsert,
            commands::history_reclean,
            commands::history_edit,
            commands::history_audio,
            commands::copy_text,
            commands::speakers_list,
            commands::speaker_rename,
            commands::speaker_delete,
            commands::speaker_style,
            commands::speaker_set_me,
            commands::speaker_merge,
            commands::unknown_name,
            commands::unknown_ignore,
            commands::enroll_start,
            commands::enroll_stop,
            commands::enroll_finish,
            commands::enroll_cancel,
            commands::dict_list,
            commands::dict_save,
            commands::dict_delete,
            commands::models_status,
            commands::model_download,
            commands::model_cancel,
            commands::model_delete,
            commands::mic_list,
            commands::mic_test_start,
            commands::mic_test_stop,
            commands::overlay_hitbox,
            commands::overlay_drag,
            commands::overlay_info,
            commands::overlay_frame,
            commands::overlay_save_pos,
            commands::dictate_toggle,
            uplink::uplink_status,
            uplink::uplink_check,
            uplink::uplink_install,
            uplink::uplink_later,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Halo");
}
