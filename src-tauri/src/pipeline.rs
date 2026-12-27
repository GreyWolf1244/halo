//! The dictation session and the layered pipeline:
//! record (live level, partial words, live speaker chip) ->
//! 1 Parakeet -> 2 speaker ID -> voice commands + vocabulary ->
//! 3 LLM cleanup -> 4 punctuation/grammar check -> 5 smart insert -> history.
//! Every layer is timed; layers 2-5 can be switched off in Settings.
//!
//! v0.1.7 speed: the release input ends a fixed quiet tail after the last
//! voiced moment (halo_engine::vad), so while the key is still held and the
//! user has paused, the heavy layers (1-3) run ahead on exactly that input
//! (Tachys, halo_engine::tachys); on release the finished result is used if
//! the input didn't change. STT and speaker ID run side by side, the LLM
//! runs only when the text needs it (halo_core::text::needs_llm), and a
//! press after a long idle re-warms the models while the user talks.

use crate::audio::{self, Recorder};
use halo_engine::focus::{FocusCfg, Gate, Pending};
use halo_engine::{core, hw::Mode, tachys::Tachys};
use crate::db::{Dictation, Latency, Speaker};
use crate::{models, now_ms, tray, AppState};
use halo_core::field::{self, FieldKind, InsertMethod, Target};
use halo_core::text::{self, CustomCommand, Replacement, Style};
use halo_core::voice;
use crate::platform::{self, HotkeyEvent};
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::OnceLock;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

pub struct Session {
    rec: Recorder,
    tachys: Arc<Tachys<core::Heard>>,
    started: Instant,
    stop: Arc<AtomicBool>,
    target: Target,
    latched: bool,
    live_speaker: Arc<Mutex<Option<(i64, u8)>>>,
    /// Speaker ids in the order the take's focus profiles were given.
    focus_ids: Vec<i64>,
}

fn emit<S: Serialize + Clone>(app: &AppHandle, ev: &str, payload: S) {
    let _ = app.emit(ev, payload);
}

fn state(app: &AppHandle, phase: &str, extra: serde_json::Value) {
    let mut v = json!({ "phase": phase });
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, x) in e {
            o.insert(k.clone(), x.clone());
        }
    }
    if debug_keys() {
        eprintln!("[halo] state: {v}");
    }
    emit(app, "halo://state", v);
}

fn stage(app: &AppHandle, name: &str, status: &str, ms: Option<u32>) {
    emit(app, "halo://stage", json!({ "stage": name, "status": status, "ms": ms }));
}

pub fn error(app: &AppHandle, reason: &str, detail: &str, soft: bool) {
    state(app, "error", json!({ "reason": reason, "detail": detail, "soft": soft }));
    tray::set_listening(app, false);
}

fn kind_str(k: FieldKind) -> &'static str {
    match k {
        FieldKind::Search => "search",
        FieldKind::AddressBar => "address_bar",
        FieldKind::RichEditor => "rich",
        FieldKind::Terminal => "terminal",
        FieldKind::Text => "text",
        FieldKind::Password => "password",
        FieldKind::NoTarget => "none",
    }
}

fn method_str(m: InsertMethod) -> &'static str {
    match m {
        InsertMethod::Type => "typed",
        InsertMethod::Paste => "pasted",
        InsertMethod::Clipboard => "clipboard",
    }
}

fn target_json(t: &Target) -> serde_json::Value {
    json!({ "kind": kind_str(t.kind), "app": t.app, "app_key": t.app_key, "host": t.host, "method": method_str(t.method) })
}

// ------------------------------------------------------------------ hotkey

/// Who saw the dictation key: the system-wide listener (Windows hook, X11
/// grab, Wayland portal) or Halo's own page (Windows, Halo's window focused).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    Hook = 1,
    Page = 2,
}

/// Which source holds the key down right now (0 = nobody). Only touched on
/// the halo-hotkey-events thread, which handles every key event in order.
static PRESSED_BY: AtomicU8 = AtomicU8::new(0);

/// HALO_DEBUG_KEYS=1: log key events and pill states (the CI UI test reads them).
pub fn debug_keys() -> bool {
    static D: OnceLock<bool> = OnceLock::new();
    *D.get_or_init(|| std::env::var_os("HALO_DEBUG_KEYS").is_some())
}

/// HALO_TEST_TRANSCRIPT (CI UI test only): dictation runs without a
/// microphone or speech model and "hears" this text, so insertion can be
/// tested end to end on a machine with neither.
fn test_transcript() -> Option<&'static str> {
    static T: OnceLock<Option<String>> = OnceLock::new();
    T.get_or_init(|| std::env::var("HALO_TEST_TRANSCRIPT").ok().filter(|t| !t.trim().is_empty())).as_deref()
}

/// Every hotkey event goes through here (on the halo-hotkey-events thread).
/// A press seen by both the hook and the page starts one dictation: a Down
/// while the other source holds the key is ignored, and the first Up (or the
/// page losing focus) ends the press. A Down from the source that already
/// holds it is a new press whose Up was lost (key changed mid-press), so it
/// counts.
pub fn on_key_event(app: &AppHandle, ev: HotkeyEvent, src: KeySource) {
    // Only Windows has a second source (the page); elsewhere events pass
    // straight through, as before (the Wayland tap-toggle fallback sends
    // presses with no release).
    if !platform::PAGE_KEYS {
        return on_hotkey(app, ev);
    }
    let s = src as u8;
    match ev {
        HotkeyEvent::Down => {
            let held = PRESSED_BY.load(Ordering::SeqCst);
            if held != 0 && held != s {
                if debug_keys() {
                    eprintln!("[halo] dictation key down from {src:?}: ignored (already down)");
                }
                return;
            }
            PRESSED_BY.store(s, Ordering::SeqCst);
            if debug_keys() {
                eprintln!("[halo] dictation key down from {src:?}");
            }
            on_hotkey(app, ev);
        }
        HotkeyEvent::Up => {
            if PRESSED_BY.swap(0, Ordering::SeqCst) == 0 {
                if debug_keys() {
                    eprintln!("[halo] dictation key up from {src:?}: ignored (not down)");
                }
                return;
            }
            if debug_keys() {
                eprintln!("[halo] dictation key up from {src:?}");
            }
            on_hotkey(app, ev);
        }
        HotkeyEvent::Cancel => {
            if debug_keys() {
                eprintln!("[halo] cancel (Esc) from {src:?}");
            }
            on_hotkey(app, ev);
        }
        _ => on_hotkey(app, ev),
    }
}

pub fn on_hotkey(app: &AppHandle, ev: HotkeyEvent) {
    let st = app.state::<AppState>();
    match ev {
        HotkeyEvent::Captured { vk, mods } => {
            let label = halo_win::keys::label(vk, mods);
            let mut s = st.settings.lock().unwrap();
            s.hotkey_vk = vk;
            s.hotkey_mods = mods;
            let _ = s.save(&st.settings_path);
            if !s.paused {
                platform::set_hotkey(vk, mods);
            }
            drop(s);
            emit(app, "halo://hotkey", json!({ "vk": vk, "mods": mods, "label": label }));
        }
        HotkeyEvent::Relabel => {
            let label = platform::hotkey_label_override().unwrap_or_else(|| st.settings.lock().unwrap().hotkey_label());
            emit(app, "halo://hotkey", json!({ "vk": 0, "mods": 0, "label": label }));
        }
        HotkeyEvent::CaptureCancelled => {
            let label = st.settings.lock().unwrap().hotkey_label();
            emit(app, "halo://hotkey", json!({ "vk": 0, "mods": 0, "label": label, "cancelled": true }));
        }
        HotkeyEvent::Cancel => cancel(app),
        // Recording a new key: nothing dictates until it's done.
        HotkeyEvent::Down | HotkeyEvent::Up if platform::is_capturing() => {}
        HotkeyEvent::Down => {
            emit(app, "halo://key", json!({ "down": true }));
            let (mode, paused) = {
                let s = st.settings.lock().unwrap();
                (s.mode.clone(), s.paused)
            };
            if paused {
                return;
            }
            let active = st.session.lock().unwrap().as_ref().map(|s| s.latched).is_some();
            if active {
                let latched = st.session.lock().unwrap().as_ref().map(|s| s.latched).unwrap_or(false);
                if mode == "toggle" || latched {
                    stop_and_process(app);
                }
            } else if !st.busy.load(Ordering::SeqCst) {
                start(app);
            }
        }
        HotkeyEvent::Up => {
            emit(app, "halo://key", json!({ "down": false }));
            let mode = st.settings.lock().unwrap().mode.clone();
            if mode != "hold" {
                return;
            }
            let mut g = st.session.lock().unwrap();
            let Some(sess) = g.as_mut() else { return };
            if sess.latched {
                return;
            }
            if sess.started.elapsed() < Duration::from_millis(300) {
                // A quick tap latches hands-free dictation; the next press stops it.
                sess.latched = true;
                drop(g);
                state(app, "listening", json!({ "latched": true }));
                return;
            }
            drop(g);
            stop_and_process(app);
        }
    }
}

// ------------------------------------------------------------------ session

/// When the last dictation finished (for the re-warm after a long idle).
static LAST_DONE: Mutex<Option<Instant>> = Mutex::new(None);
const REWARM_AFTER: Duration = Duration::from_secs(20);

/// The speaker profile (if any) a take's embedding confidently matches, without changing it.
fn match_speaker(speakers: &[Speaker], e: &[f32]) -> Option<(Speaker, voice::Match)> {
    let cents: Vec<Vec<f32>> = speakers.iter().map(|s| s.centroid.clone()).collect();
    voice::best_match(e, &cents).filter(|m| m.confident).map(|m| (speakers[m.index].clone(), m))
}

/// Should the release (and the speculative pass) embed the voice?
fn speaker_wanted(st: &AppState, settings: &crate::settings::Settings) -> bool {
    settings.layers.speaker && models::is_ready(&st.models_dir, &models::SPEAKER) && !st.db.lock().unwrap().speakers().is_empty()
}

/// Speaker ID at release, beside the speech model. Not on a 2-core machine
/// (v0.1.9): there the two models would share the same cores and slow the
/// speech model down, so the voice heard by the live chip while the key was
/// held is used instead.
fn speaker_at_release(st: &AppState, settings: &crate::settings::Settings) -> bool {
    speaker_wanted(st, settings) && !halo_engine::hw::detect().low_core()
}

/// "Focus on my voice" for a take (v0.2.0): on by default when a voice is
/// enrolled ("auto"); needs the speaker model. Returns the config and the
/// speaker ids its profiles stand for.
fn focus_cfg(st: &AppState, settings: &crate::settings::Settings) -> Option<(FocusCfg, Vec<i64>)> {
    if !models::is_ready(&st.models_dir, &models::SPEAKER) {
        return None;
    }
    let speakers = st.db.lock().unwrap().speakers();
    let on = match settings.focus_voice.as_str() {
        "on" => true,
        "off" => false,
        _ => !speakers.is_empty(),
    };
    if !on {
        return None;
    }
    let cfg = FocusCfg { spk: st.spk.clone(), profiles: speakers.iter().map(|s| s.centroid.clone()).collect(), sens: halo_core::focus::Sensitivity::parse(&settings.focus_level), lite: halo_engine::hw::detect().low_core() };
    Some((cfg, speakers.iter().map(|s| s.id).collect()))
}

/// The enrolled speaker a focus decision kept, if any.
fn focus_speaker(gate: Option<&Gate>, ids: &[i64], speakers: &[Speaker]) -> Option<Speaker> {
    let p = gate?.decision.profile?;
    let id = *ids.get(p)?;
    speakers.iter().find(|s| s.id == id).cloned()
}

/// The transcript after focus (other voices masked out). Never empty when
/// the speech model heard something.
fn focused_text(gate: Option<&Gate>, h: &core::Heard) -> String {
    match gate {
        Some(g) => {
            let t = g.apply(h);
            if t.trim().is_empty() {
                h.raw.clone()
            } else {
                t
            }
        }
        None => h.raw.clone(),
    }
}

/// Speed / Balanced / Quality in effect ("auto" follows the hardware tier).
pub fn speed_mode(st: &AppState, settings: &crate::settings::Settings) -> Mode {
    Mode::resolve(&settings.speed, *st.tier.lock().unwrap())
}

/// The LLM request the release would make for this transcript, or None if the
/// release wouldn't call the LLM. Shared by the speculative pass and `process`
/// so both make the very same request (the LLM remembers its answer).
fn cleanup_plan(st: &AppState, settings: &crate::settings::Settings, raw: &str, speaker: Option<&Speaker>, app_key: &str) -> (Dict, text::CommandResult, String, Style, bool) {
    let dict = load_dict(st, speaker.map(|s| s.id));
    let cmd = text::apply_voice_commands(raw, &dict.commands);
    let learned: HashMap<String, String> = speaker.map(|s| s.corrections.iter().cloned().collect()).unwrap_or_default();
    let (working, _vocab_fixes) = text::correct_vocabulary(&cmd.text, &dict.vocab, &learned);
    let style = style_for(settings, app_key, speaker);
    let cleanup_on = settings.layers.cleanup && style != Style::Verbatim;
    let llm_ready = models::is_ready(&st.models_dir, models::llm_for(&settings.llm_size));
    let fixes_from: Vec<String> = speaker.map(|s| s.corrections.iter().map(|(a, _)| a.clone()).collect()).unwrap_or_default();
    let use_llm = cleanup_on
        && speed_mode(st, settings).llm()
        && llm_ready
        && !working.trim().is_empty()
        && (!fast_cleanup() || text::needs_llm(&working, style) || text::vocab_suspect(&working, &dict.vocab, &fixes_from));
    (dict, cmd, working, style, use_llm)
}

/// HALO_ALWAYS_LLM=1 runs the LLM on every dictation (v0.1.6 behaviour).
fn fast_cleanup() -> bool {
    static F: OnceLock<bool> = OnceLock::new();
    *F.get_or_init(|| std::env::var_os("HALO_ALWAYS_LLM").is_none())
}

/// What the speculative pass runs: layers 1-3 on the canonical input, no side effects.
fn spec_runner(app: &AppHandle, target: Target, settings: crate::settings::Settings, focus_ids: Vec<i64>) -> halo_engine::tachys::Runner<core::Heard> {
    let app = app.clone();
    Arc::new(move |input: &halo_engine::vad::Input, gate: Option<&Gate>, cancel: &AtomicBool| {
        let st = app.state::<AppState>();
        // With focus on, the window embeddings say who is talking.
        let want_spk = gate.is_none() && speaker_at_release(&st, &settings);
        let h = core::hear_input(&st.stt, if want_spk { Some(&*st.spk) } else { None }, input, true).ok()?;
        let raw = focused_text(gate, &h);
        if cancel.load(Ordering::SeqCst) || raw.trim().is_empty() {
            return Some(h);
        }
        let speakers = st.db.lock().unwrap().speakers();
        let speaker = match gate {
            Some(_) => focus_speaker(gate, &focus_ids, &speakers),
            None => h.embedding.as_ref().and_then(|e| match_speaker(&speakers, e)).map(|(s, _)| s),
        };
        let (dict, _cmd, working, style, use_llm) = cleanup_plan(&st, &settings, &raw, speaker.as_ref(), &target.app_key);
        if use_llm {
            let fixes: Vec<(String, String)> = speaker.as_ref().map(|s| s.corrections.clone()).unwrap_or_default();
            let req = crate::llm::Request { text: &working, style, app: &target.app, vocab: &dict.vocab, fixes: &fixes };
            if speed_mode(&st, &settings).llm_budget_ms().is_some() {
                // Balanced: clean up in the background; the release waits for
                // it at most its budget (a Tachys hit never waits on the LLM).
                st.llm.prefetch(&req);
            } else {
                st.llm.cleanup_with(&req, cancel).ok()?;
            }
        }
        Some(h)
    })
}

pub fn start(app: &AppHandle) {
    // The press time, not when the mic and focus lookup are ready: looking up
    // the focused field can take a while (UI Automation into Halo's own
    // WebView2 page took about a second in CI), and a hold measured from
    // after that would look like a quick tap and latch hands-free mode.
    let pressed_at = Instant::now();
    let st = app.state::<AppState>();
    let fake = test_transcript().is_some();
    if !fake && !models::is_ready(&st.models_dir, &models::STT) {
        if !st.settings.lock().unwrap().onboarded {
            return; // first-run key test: the onboarding page just watches halo://key
        }
        error(app, "Speech model not downloaded", "Open Halo > Models to download Parakeet", false);
        crate::show_main(app, Some("models"));
        return;
    }
    let settings = st.settings.lock().unwrap().clone();
    // Mic first so the first word isn't lost while focus is looked up.
    let rec = match if fake { Ok(Recorder::silent()) } else { Recorder::start(settings.mic.clone()) } {
        Ok(r) => r,
        Err(e) => {
            error(app, "Microphone unavailable", &e, false);
            return;
        }
    };
    let capture_ms = pressed_at.elapsed().as_secs_f64() * 1000.0;
    if debug_keys() {
        eprintln!("[halo] timing press->capture started {capture_ms:.1} ms (stream reused: {}, pre-roll {} samples)", rec.reused, rec.pre_roll);
    }
    // A press after a long idle: re-warm the models while the user talks.
    let idle = LAST_DONE.lock().unwrap().map(|t| t.elapsed() > REWARM_AFTER).unwrap_or(false);
    if idle && !fake {
        let (stt, llm) = (st.stt.clone(), st.llm.clone());
        std::thread::spawn(move || {
            if stt.is_loaded() {
                let _ = stt.warm();
            }
            llm.rewarm();
        });
    }
    let focus = platform::focus_info();
    let mut target = field::classify(&focus, false);
    if !settings.layers.smart_insert {
        target.kind = FieldKind::Text;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let live = rec.live.clone();
    let live_speaker = Arc::new(Mutex::new(None));
    let (focus, focus_ids) = match if fake { None } else { focus_cfg(&st, &settings) } {
        Some((c, ids)) => (Some(c), ids),
        None => (None, vec![]),
    };
    // v0.2.2: long takes are transcribed chunk by chunk while the key is held.
    let chunk = if fake { 0.0 } else { halo_engine::hw::chunk_secs(*st.tier.lock().unwrap()) };
    let tachys = Tachys::new(live.clone(), st.vad_model.as_deref(), spec_runner(app, target.clone(), settings.clone(), focus_ids.clone()), !fake && tachys_on(), focus, chunk, Some(st.stt.clone()));
    tachys.watch();
    *st.session.lock().unwrap() = Some(Session { rec, tachys: tachys.clone(), started: pressed_at, stop: stop.clone(), target: target.clone(), latched: false, live_speaker: live_speaker.clone(), focus_ids });
    platform::set_active(true);
    tray::set_listening(app, true);
    state(app, "listening", json!({ "target": target_json(&target), "latched": false }));

    // Level meter, 30 fps.
    {
        let app = app.clone();
        let stop = stop.clone();
        let live = live.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                emit(&app, "halo://level", live.level(60));
                std::thread::sleep(Duration::from_millis(33));
            }
        });
    }
    // Live partial words + speaker chip.
    {
        let app = app.clone();
        let stop = stop.clone();
        let speaker_on = settings.layers.speaker && settings.auto_speaker;
        // Weak machine: a shorter, less frequent preview, so a preview decode
        // still running at release can't hold the release up for long.
        let (preview_secs, preview_every) = halo_engine::hw::partials(*st.tier.lock().unwrap());
        std::thread::spawn(move || {
            let st = app.state::<AppState>();
            let mut last_text = String::new();
            let mut last_spk = Instant::now() - Duration::from_secs(10);
            let mut last_focus_emb: Option<Vec<f32>> = None;
            std::thread::sleep(Duration::from_millis(500));
            let mut seen = 0;
            while !stop.load(Ordering::SeqCst) {
                let secs = live.seconds();
                // Only when something new was said, and never in the speculative pass's way (same model).
                let ep = tachys.voice_epoch();
                let fresh = ep != seen || !tachys.has_vad();
                if st.stt.is_loaded() && !tachys.busy() && fresh {
                    seen = ep;
                    let snap = live.snapshot_16k(preview_secs);
                    if let Some(t) = st.stt.try_transcribe(&snap) {
                        if !t.is_empty() && t != last_text && !stop.load(Ordering::SeqCst) {
                            last_text = t.clone();
                            emit(&app, "halo://partial", json!({ "text": t, "clipped": secs > preview_secs }));
                        }
                    }
                }
                if speaker_on && secs >= 1.6 && last_spk.elapsed() > Duration::from_millis(2500) && st.spk.is_loaded() && !tachys.busy() {
                    last_spk = Instant::now();
                    // v0.2.2: with Focus on, the newest focus window already
                    // has an embedding: the chip reads it (no second model run
                    // competing with the speech model on a weak machine).
                    let emb = if tachys.has_focus() {
                        let e = tachys.focus_latest();
                        if e.is_some() && e != last_focus_emb {
                            last_focus_emb = e.clone();
                            e
                        } else {
                            None
                        }
                    } else {
                        let snap = live.snapshot_16k(6.0);
                        st.spk.try_embed(&snap)
                    };
                    if let Some(e) = emb {
                        let speakers = st.db.lock().unwrap().speakers();
                        let cents: Vec<Vec<f32>> = speakers.iter().map(|s| s.centroid.clone()).collect();
                        match voice::best_match(&e, &cents) {
                            Some(m) => {
                                let s = &speakers[m.index];
                                *live_speaker.lock().unwrap() = Some((s.id, m.confidence));
                                emit(&app, "halo://speaker", json!({ "id": s.id, "name": s.name, "color": s.color, "confidence": m.confidence, "known": true }));
                            }
                            None if !speakers.is_empty() => {
                                emit(&app, "halo://speaker", json!({ "id": null, "name": "New voice", "color": "#ffcf6b", "confidence": 0, "known": false }));
                            }
                            None => {}
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(preview_every));
            }
        });
    }
}

pub fn cancel(app: &AppHandle) {
    let st = app.state::<AppState>();
    let sess = st.session.lock().unwrap().take();
    platform::set_active(false);
    tray::set_listening(app, false);
    if let Some(s) = sess {
        s.stop.store(true, Ordering::SeqCst);
        s.tachys.abort();
        std::thread::spawn(move || {
            let _ = s.rec.stop();
        });
    }
    state(app, "idle", json!({ "cancelled": true }));
}

/// HALO_TACHYS=0 turns speculative transcription off (A/B runs).
fn tachys_on() -> bool {
    std::env::var("HALO_TACHYS").map(|v| v != "0").unwrap_or(true)
}

pub fn stop_and_process(app: &AppHandle) {
    let released = Instant::now();
    let st = app.state::<AppState>();
    let Some(sess) = st.session.lock().unwrap().take() else { return };
    sess.stop.store(true, Ordering::SeqCst);
    platform::set_active(false);
    tray::set_listening(app, false);
    let duration_ms = sess.started.elapsed().as_millis() as u32;
    st.busy.store(true, Ordering::SeqCst);
    state(app, "polishing", json!({}));
    // v0.2.2: look the focused field up now, beside the speech model, not after it.
    let pre_focus = platform::focus_soon();
    let app = app.clone();
    std::thread::spawn(move || {
        let st = app.state::<AppState>();
        let live_spk = *sess.live_speaker.lock().unwrap();
        let target = sess.target.clone();
        let res = match sess.rec.stop_native() {
            Ok((native, _rate)) => {
                let (input, pending, heard, outcome) = sess.tachys.finish(&native);
                process(&app, input, heard, pending, &sess.focus_ids, outcome, released, duration_ms, target, live_spk, pre_focus)
            }
            Err(e) => Err(("Microphone error".to_string(), e)),
        };
        if let Err((reason, detail)) = res {
            error(&app, &reason, &detail, false);
        }
        *LAST_DONE.lock().unwrap() = Some(Instant::now());
        st.busy.store(false, Ordering::SeqCst);
    });
}

// ------------------------------------------------------------------ pipeline

struct Dict {
    vocab: Vec<String>,
    replacements: Vec<Replacement>,
    snippets: Vec<Replacement>,
    commands: Vec<CustomCommand>,
    ids: Vec<i64>,
}

fn load_dict(st: &AppState, speaker: Option<i64>) -> Dict {
    let all = st.db.lock().unwrap().dictionary();
    let mut d = Dict { vocab: vec![], replacements: vec![], snippets: vec![], commands: vec![], ids: vec![] };
    for e in all.into_iter().filter(|e| e.enabled && (e.speaker_id.is_none() || e.speaker_id == speaker)) {
        match e.kind.as_str() {
            "word" => d.vocab.push(e.key),
            "replace" => d.replacements.push(Replacement { from: e.key, to: e.value }),
            "snippet" => d.snippets.push(Replacement { from: e.key, to: e.value }),
            "command" => d.commands.push(CustomCommand { phrase: e.key, output: e.value }),
            _ => continue,
        }
        d.ids.push(e.id);
    }
    d
}

pub fn style_for(settings: &crate::settings::Settings, app_key: &str, speaker: Option<&Speaker>) -> Style {
    if let Some(s) = speaker {
        if s.style != "auto" && !s.style.is_empty() {
            return Style::parse(&s.style);
        }
    }
    Style::parse(settings.app_styles.get(app_key).unwrap_or(&settings.default_style))
}

fn ms(t: Instant) -> u32 {
    t.elapsed().as_millis() as u32
}

type PResult = Result<(), (String, String)>;

#[allow(clippy::too_many_arguments)]
fn process(
    app: &AppHandle,
    input: halo_engine::vad::Input,
    heard: Option<core::Heard>,
    pending: Pending,
    focus_ids: &[i64],
    outcome: halo_engine::tachys::Outcome,
    released: Instant,
    duration_ms: u32,
    start_target: Target,
    live_spk: Option<(i64, u8)>,
    pre_focus: std::sync::mpsc::Receiver<halo_core::field::FocusInfo>,
) -> PResult {
    let st = app.state::<AppState>();
    let settings = st.settings.lock().unwrap().clone();
    let t0 = Instant::now();
    let mut lat = Latency::default();
    let hit = heard.is_some();

    // 1 + 2. Speech -> text, and who is talking (side by side; done already on a Tachys hit).
    stage(app, "transcribe", "active", None);
    let t = Instant::now();
    let speakers = st.db.lock().unwrap().speakers();
    let focus_on = !matches!(pending, Pending::Off);
    let want_spk = test_transcript().is_none() && !focus_on && speaker_at_release(&st, &settings);
    let h = match (test_transcript(), heard) {
        (Some(t), _) => core::Heard { raw: t.to_string(), ..Default::default() },
        (None, Some(h)) => h,
        (None, None) => core::hear_input(&st.stt, if want_spk { Some(&*st.spk) } else { None }, &input, true).map_err(|e| ("Couldn't transcribe".to_string(), e))?,
    };
    // Focus on my voice: the last windows were embedded beside the speech model.
    let (gate, focus_wait_ms) = pending.wait();
    let raw = focused_text(gate.as_ref(), &h);
    let hear_ms = ms(t);
    lat.stt = Some(if hit { 0 } else { h.stt_ms as u32 });
    stage(app, "transcribe", "done", lat.stt);
    if raw.trim().is_empty() {
        error(app, "Didn't catch that", "Hold the key a little longer and speak up", true);
        return Ok(());
    }

    let mut speaker: Option<Speaker> = None;
    let mut speaker_conf = 0u8;
    let embedding: Option<Vec<f32>> = h.embedding.clone();
    if let Some(mut s) = focus_speaker(gate.as_ref(), focus_ids, &speakers) {
        // The voice focus kept is an enrolled one: it adapts only from the
        // windows that matched it with high confidence (never from other voices).
        let d = &gate.as_ref().unwrap().decision;
        speaker_conf = voice::confidence(d.score, 0.3);
        if let Some(a) = &d.adapt {
            s.centroid = voice::adapt(&s.centroid, a, s.samples, 50);
            s.samples += 1;
            s.learned_secs += d.adapt_secs as f64;
        }
        st.db.lock().unwrap().update_speaker_voice(s.id, &s.centroid, s.samples, s.learned_secs, now_ms());
        speaker = Some(s);
    } else if want_spk {
        stage(app, "speaker", "active", None);
        let t = Instant::now();
        if let Some(e) = &embedding {
            if let Some((mut s, m)) = match_speaker(&speakers, e) {
                speaker_conf = m.confidence;
                if m.score >= voice::ADAPT {
                    // Adapt: the profile slowly follows the voice it hears.
                    s.centroid = voice::adapt(&s.centroid, e, s.samples, 50);
                    s.samples += 1;
                }
                s.learned_secs += duration_ms as f64 / 1000.0;
                st.db.lock().unwrap().update_speaker_voice(s.id, &s.centroid, s.samples, s.learned_secs, now_ms());
                speaker = Some(s);
            }
        }
        lat.speaker = Some((if hit { 0 } else { h.speaker_ms as u32 }) + ms(t));
        stage(app, "speaker", "done", lat.speaker);
    } else if let Some((id, conf)) = live_spk {
        speaker = speakers.iter().find(|s| s.id == id).cloned();
        speaker_conf = conf;
    } else if speakers.len() == 1 && !settings.layers.speaker {
        speaker = speakers.first().cloned();
    }

    // Voice commands + vocabulary (custom words and this speaker's learned fixes).
    let (dict, cmd, mut working, style, use_llm) = cleanup_plan(&st, &settings, &raw, speaker.as_ref(), &start_target.app_key);

    // 3. Cleanup (the LLM only when the text needs it; the speculative pass may have done it already)
    let cleanup_on = settings.layers.cleanup && style != Style::Verbatim;
    if cleanup_on && !working.trim().is_empty() {
        stage(app, "clean", "active", None);
        let t = Instant::now();
        if use_llm {
            let fixes: Vec<(String, String)> = speaker.as_ref().map(|s| s.corrections.clone()).unwrap_or_default();
            let req = crate::llm::Request { text: &working, style, app: &start_target.app, vocab: &dict.vocab, fixes: &fixes };
            match halo_engine::hw::cleanup_budget(speed_mode(&st, &settings), released.elapsed()) {
                None => match st.llm.cleanup(&req) {
                    Ok(c) => working = c,
                    Err(e) => eprintln!("[halo] cleanup: {e}"),
                },
                // Balanced: never hold the text back more than ~1 s, and
                // (v0.2.2) only as long as the whole wait can still stay
                // under 1.5 s; past that the rule-based cleanup below is
                // what goes in, at once.
                Some(b) => match st.llm.cleanup_within(&req, b) {
                    halo_engine::llm::Within::Done(c) => working = c,
                    other => eprintln!("[halo] cleanup: rule-based text used ({other:?})"),
                },
            }
        }
        working = text::strip_fillers(&working);
        lat.clean = Some(ms(t));
        stage(app, "clean", "done", lat.clean);
    } else {
        stage(app, "clean", "skipped", None);
    }
    let cleaned = working.clone();

    // 4. Punctuation & grammar
    if settings.layers.grammar {
        stage(app, "check", "active", None);
        let t = Instant::now();
        working = text::grammar_check(&working, style).text;
        lat.check = Some(ms(t));
        stage(app, "check", "done", lat.check);
    } else {
        stage(app, "check", "skipped", None);
    }
    working = text::restore_caps(&working, &cmd.caps);
    working = text::apply_replacements(&working, &dict.replacements);
    let (expanded, _n) = text::expand_snippets(&working, &dict.snippets);
    let mut final_text = expanded.trim_matches(' ').to_string();
    if final_text.trim().is_empty() {
        state(app, "idle", json!({ "scratched": true }));
        return Ok(());
    }

    // 5. Insert
    stage(app, "insert", "active", None);
    let t = Instant::now();
    // Looked up at release (v0.2.2); look again only if that didn't answer.
    let focus = pre_focus.recv_timeout(Duration::from_millis(600)).unwrap_or_else(|_| platform::focus_info());
    let mut target = field::classify(&focus, final_text.chars().count() > field::LONG_TEXT_CHARS);
    if !settings.layers.smart_insert {
        target.kind = FieldKind::Text;
        target.method = if final_text.chars().count() > field::LONG_TEXT_CHARS { InsertMethod::Paste } else { InsertMethod::Type };
    }
    if matches!(target.kind, FieldKind::Search | FieldKind::AddressBar) {
        final_text = text::search_text(&final_text, settings.search_mode, &dict.vocab);
    }
    // v0.2.2: no fixed 40 ms settle; the key is already up (and any
    // modifier still held is waited for).
    platform::wait_modifiers_released(800);
    let mut inserted_ok = true;
    let mut fail_reason = String::new();
    let result = match target.method {
        // Fast typing for short text, paste for long text in plain fields
        // (halo_core::field::insert_plan); typing falls back to paste.
        InsertMethod::Type | InsertMethod::Paste => {
            let (r, how) = platform::insert_text(&final_text, &target, settings.restore_clipboard);
            target.method = if how == "typed" { InsertMethod::Type } else { InsertMethod::Paste };
            r
        }
        InsertMethod::Clipboard => {
            inserted_ok = false;
            fail_reason = if target.kind == FieldKind::Password { "Halo won't type into password fields".into() } else { "No text box selected".into() };
            platform::copy_text(&final_text)
        }
    };
    if let Err(e) = result {
        inserted_ok = false;
        fail_reason = e;
        target.method = InsertMethod::Clipboard;
        let _ = platform::copy_text(&final_text);
    }
    lat.insert = Some(ms(t));
    lat.total = ms(released);
    // Refine the hardware tier with this machine's real speech-model speed.
    {
        let llm_prompt = st.llm.calib().map(|c| c.prompt_ms_per_token);
        let t = halo_engine::hw::detect().tier(halo_engine::hw::stt_rtf(&st.stt), llm_prompt);
        crate::set_tier(&st, t);
    }
    if let Some(g) = &gate {
        if g.decision.dropped_secs > 0.0 {
            let mut s = st.settings.lock().unwrap();
            s.focus_dropped_secs += g.decision.dropped_secs as f64;
            let _ = s.save(&st.settings_path);
        }
        if debug_keys() {
            eprintln!("[halo] focus {:?} windows {} dropped {:.2} s, embedded while held {:.0} ms, waited at release {:.0} ms", g.decision.mode, g.windows.len(), g.decision.dropped_secs, outcome.focus_hold_ms, focus_wait_ms);
        }
    }
    if debug_keys() {
        eprintln!(
            "[halo] timing release->text {} ms (tachys {}, waited {:.0} ms, passes {}, trimmed {:.2} s, chunks {}/{} done while held) vad {:.1} hear {} (stt {:.0}, speaker {:.0}) clean {:?} (llm {}) check {:?} insert {:?} process {} ms",
            lat.total, if hit { "hit" } else { "miss" }, outcome.waited_ms, outcome.started, outcome.trimmed_secs, outcome.chunks_ready, outcome.chunks, outcome.vad_ms, hear_ms, h.stt_ms, h.speaker_ms, lat.clean, use_llm, lat.check, lat.insert, ms(t0)
        );
    }
    stage(app, "insert", if inserted_ok { "done" } else { "failed" }, lat.insert);

    // History
    let words = text::word_count(&final_text) as u32;
    let fillers = text::removed_fillers(&raw, &cleaned);
    let d = Dictation {
        id: 0,
        ts: now_ms(),
        app: target.app.clone(),
        app_key: target.app_key.clone(),
        host: target.host.clone(),
        exe: focus.exe.clone(),
        title: focus.window_title.chars().take(160).collect(),
        kind: kind_str(target.kind).into(),
        method: method_str(target.method).into(),
        speaker_id: speaker.as_ref().map(|s| s.id),
        speaker: speaker.as_ref().map(|s| s.name.clone()).unwrap_or_default(),
        speaker_conf,
        raw: raw.clone(),
        cleaned: cleaned.clone(),
        final_text: final_text.clone(),
        words,
        duration_ms,
        latency: lat.clone(),
        fillers,
        change_rate: text::change_rate(&raw, &final_text),
        edited_text: None,
        edited_words: None,
        audio: false,
        style: format!("{style:?}").to_lowercase(),
        commands: cmd.fired.clone(),
    };
    let id = st.db.lock().unwrap().insert_dictation(&d).unwrap_or(0);
    st.db.lock().unwrap().dict_used(&dict.ids);
    *st.last_latency.lock().unwrap() = lat.clone();
    if settings.keep_audio && id > 0 {
        let path = st.audio_dir.join(format!("{id}.wav"));
        if audio::write_wav(&path, &input.concat()).is_ok() {
            st.db.lock().unwrap().set_audio(id, true);
        }
    }
    // Unknown voice: remember it so it can be named on the Speakers page.
    if speaker.is_none() {
        if let Some(e) = embedding {
            let db = st.db.lock().unwrap();
            let unknowns = db.unknowns();
            let cents: Vec<Vec<f32>> = unknowns.iter().map(|u| u.centroid.clone()).collect();
            match voice::best_match(&e, &cents).filter(|m| m.score >= 0.55) {
                Some(m) => {
                    let u = &unknowns[m.index];
                    db.upsert_unknown(Some(u.id), &voice::adapt(&u.centroid, &e, u.count, 20), u.count + 1, now_ms(), id);
                }
                None => db.upsert_unknown(None, &voice::normalize(&e), 1, now_ms(), id),
            }
            drop(db);
            emit(app, "halo://unknown-voice", json!({ "dictation": id }));
        }
    }
    let mut saved = d;
    saved.id = id;
    emit(app, "halo://dictation", &saved);
    if inserted_ok {
        state(
            app,
            "inserted",
            json!({ "app": target.app, "kind": kind_str(target.kind), "method": method_str(target.method), "words": words, "ms": lat.total, "speaker": saved.speaker, "text": final_text }),
        );
    } else if fail_reason.starts_with("Copied") {
        // Linux/Wayland without typing permission: the text is on the clipboard.
        error(app, "Copied — press Ctrl+V", "Halo isn't allowed to type here yet", false);
    } else {
        error(app, &fail_reason, "Copied to clipboard instead", false);
    }
    Ok(())
}

/// Re-run cleanup on a history item's raw text with another style.
pub fn reclean(app: &AppHandle, id: i64, style: Style) -> Result<Dictation, String> {
    let st = app.state::<AppState>();
    let d = st.db.lock().unwrap().get_dictation(id).ok_or("Not found")?;
    let settings = st.settings.lock().unwrap().clone();
    let speaker = d.speaker_id.and_then(|s| st.db.lock().unwrap().speaker(s));
    let dict = load_dict(&st, d.speaker_id);
    let cmd = text::apply_voice_commands(&d.raw, &dict.commands);
    let learned: HashMap<String, String> = speaker.as_ref().map(|s| s.corrections.iter().cloned().collect()).unwrap_or_default();
    let (mut w, _) = text::correct_vocabulary(&cmd.text, &dict.vocab, &learned);
    if style != Style::Verbatim {
        if models::is_ready(&st.models_dir, models::llm_for(&settings.llm_size)) {
            let fixes = speaker.as_ref().map(|s| s.corrections.clone()).unwrap_or_default();
            let req = crate::llm::Request { text: &w, style, app: &d.app, vocab: &dict.vocab, fixes: &fixes };
            if let Ok(c) = st.llm.cleanup(&req) {
                w = c;
            }
        }
        w = text::strip_fillers(&w);
    }
    let cleaned = w.clone();
    w = text::grammar_check(&w, style).text;
    w = text::restore_caps(&w, &cmd.caps);
    w = text::apply_replacements(&w, &dict.replacements);
    let (w, _) = text::expand_snippets(&w, &dict.snippets);
    let w = if d.kind == "search" || d.kind == "address_bar" { text::search_text(&w, settings.search_mode, &dict.vocab) } else { w };
    let rate = text::change_rate(&d.raw, &w);
    let style_s = format!("{style:?}").to_lowercase();
    st.db.lock().unwrap().update_cleaned(id, &cleaned, &w, &style_s, rate)?;
    let d = st.db.lock().unwrap().get_dictation(id);
    d.ok_or_else(|| "Not found".into())
}

/// Hide Halo, wait for focus to land back in the previous app, then insert.
pub fn reinsert(app: &AppHandle, text_: String) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.minimize();
    }
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(450));
        let focus = platform::focus_info();
        let target = field::classify(&focus, text_.chars().count() > field::LONG_TEXT_CHARS);
        let restore = app.state::<AppState>().settings.lock().unwrap().restore_clipboard;
        let r = match target.method {
            InsertMethod::Type => platform::type_text(&text_, target.soft_newlines).or_else(|_| platform::paste_text(&text_, restore)),
            InsertMethod::Paste => platform::paste_text(&text_, restore),
            InsertMethod::Clipboard => Err("No text box selected".into()),
        };
        match r {
            Ok(()) => state(&app, "inserted", json!({ "app": target.app, "kind": kind_str(target.kind), "method": method_str(target.method), "words": text::word_count(&text_), "ms": 0 })),
            Err(e) => {
                let _ = platform::copy_text(&text_);
                error(&app, &e, "Copied to clipboard instead", false);
            }
        }
    });
}
