//! Tauri commands called from the main window and the pill overlay.

use crate::db::{DictEntry, Dictation, HistoryQuery};
use crate::{audio, local_day_hour, models, now_ms, pipeline, AppState};
use base64::Engine;
use halo_core::{stats, text, voice};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

type R<T> = Result<T, String>;

const COLORS: [&str; 6] = ["#ffcf6b", "#5ff5dc", "#9b7bff", "#ff8ad8", "#7ec8ff", "#b6f36a"];

// ------------------------------------------------------------------ app

#[tauri::command(rename_all = "snake_case")]
pub fn app_info(app: AppHandle, st: State<'_, AppState>) -> Value {
    let s = st.settings.lock().unwrap();
    json!({
        "version": app.package_info().version.to_string(),
        "platform": std::env::consts::OS,
        "hotkey": crate::platform::hotkey_label_override().unwrap_or_else(|| s.hotkey_label()),
        "hook_error": crate::platform::hotkey_error().or_else(|| st.hook_error.lock().unwrap().clone()),
        "os": crate::platform::info(),
        "data_dir": st.data_dir.to_string_lossy(),
        "models_dir": st.models_dir.to_string_lossy(),
        "compute": "CPU",
        "threads": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4),
        // HALO_NO_PAGE_KEYS=1 turns the page's forwarding off (CI diagnostics only).
        "page_keys": crate::platform::PAGE_KEYS && std::env::var_os("HALO_NO_PAGE_KEYS").is_none(),
        "debug_keys": pipeline::debug_keys(),
    })
}

/// The page's own diagnostics (HALO_DEBUG_KEYS=1 only; the CI UI test reads them).
#[tauri::command(rename_all = "snake_case")]
pub fn debug_log(msg: String) {
    if pipeline::debug_keys() {
        eprintln!("[halo] page: {}", msg.chars().take(300).collect::<String>());
    }
}

#[tauri::command(rename_all = "snake_case")]
pub fn window_minimize(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.minimize();
    }
}

#[tauri::command(rename_all = "snake_case")]
pub fn window_toggle_maximize(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        if w.is_maximized().unwrap_or(false) {
            let _ = w.unmaximize();
        } else {
            let _ = w.maximize();
        }
    }
}

#[tauri::command(rename_all = "snake_case")]
pub fn window_close(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
}

#[tauri::command(rename_all = "snake_case")]
pub fn app_quit(app: AppHandle) {
    app.exit(0);
}

// ------------------------------------------------------------------ settings

fn settings_json(st: &AppState) -> Value {
    let s = st.settings.lock().unwrap();
    let mut v = serde_json::to_value(&*s).unwrap_or_default();
    v["hotkey_label"] = json!(crate::platform::hotkey_label_override().unwrap_or_else(|| s.hotkey_label()));
    v
}

#[tauri::command(rename_all = "snake_case")]
pub fn settings_get(st: State<'_, AppState>) -> Value {
    settings_json(&st)
}

#[tauri::command(rename_all = "snake_case")]
pub fn settings_set(app: AppHandle, st: State<'_, AppState>, patch: Value) -> R<Value> {
    let old = st.settings.lock().unwrap().clone();
    let new = old.patch(&patch)?;
    new.save(&st.settings_path)?;
    *st.settings.lock().unwrap() = new.clone();
    if new.hotkey_vk != old.hotkey_vk || new.hotkey_mods != old.hotkey_mods || new.paused != old.paused {
        if new.paused {
            crate::platform::set_hotkey(0, 0);
        } else {
            crate::platform::set_hotkey(new.hotkey_vk, new.hotkey_mods);
        }
        crate::tray::set_paused(&app, new.paused);
    }
    if new.autostart != old.autostart {
        use tauri_plugin_autostart::ManagerExt;
        let al = app.autolaunch();
        let r = if new.autostart { al.enable() } else { al.disable() };
        if let Err(e) = r {
            eprintln!("[halo] autostart: {e}");
        }
    }
    if new.llm_size != old.llm_size {
        st.llm.set_path(models::dest_path(&st.models_dir, models::llm_for(&new.llm_size)));
        crate::warm(&app);
    } else if new.speed != old.speed && crate::pipeline::speed_mode(&st, &new).llm() && !st.llm.is_loaded() {
        // Leaving Speed: load the cleanup model now, not on the next dictation.
        crate::warm(&app);
    }
    st.overlay.locked.store(new.pill_locked, Ordering::SeqCst);
    if new.linux_pill_mode != old.linux_pill_mode {
        crate::overlay::refresh(&app);
    }
    let v = settings_json(&st);
    let _ = app.emit("halo://settings", v.clone());
    Ok(v)
}

#[tauri::command(rename_all = "snake_case")]
pub fn hotkey_capture(on: bool) {
    crate::platform::set_capture(on);
}

/// The Settings page saw the key itself (keydown in Halo's own window) while
/// recording. Used only if the system-wide listener hasn't already taken a key
/// (it swallows what it records, so normally the page never sees it). Returns
/// whether this key was taken.
#[tauri::command(rename_all = "snake_case")]
pub fn hotkey_record(app: AppHandle, vk: u32, mods: u8) -> bool {
    if vk == 0 || !crate::platform::is_capturing() {
        return false;
    }
    eprintln!("[halo] key recorded by the page: vk={vk:#04x} mods={mods}");
    crate::platform::set_capture(false);
    crate::pipeline::on_hotkey(&app, crate::platform::HotkeyEvent::Captured { vk, mods });
    true
}

/// Halo's own page saw the dictation key (Windows, Halo's window focused:
/// the keyboard hook may not see keys there). `action` is "down", "up"
/// (also sent when the page loses focus mid-press) or "cancel" (Esc). Goes
/// through the same path as the hook, so a press both see starts one
/// dictation. Returns whether the event was passed on.
#[tauri::command(rename_all = "snake_case")]
pub fn dictation_key(st: State<'_, AppState>, action: String) -> bool {
    if !crate::platform::PAGE_KEYS || crate::platform::is_capturing() {
        return false;
    }
    let ev = match action.as_str() {
        "down" => crate::platform::HotkeyEvent::Down,
        "up" => crate::platform::HotkeyEvent::Up,
        "cancel" if crate::platform::is_listening() => crate::platform::HotkeyEvent::Cancel,
        _ => return false,
    };
    if ev == crate::platform::HotkeyEvent::Down && st.settings.lock().unwrap().paused {
        return false;
    }
    let tx = st.key_tx.lock().unwrap().clone();
    match tx {
        Some(tx) => tx.send((ev, crate::pipeline::KeySource::Page)).is_ok(),
        None => false,
    }
}

/// Linux/Wayland: open the desktop's shortcut dialog for Halo.
#[tauri::command(rename_all = "snake_case")]
pub async fn hotkey_configure() -> R<()> {
    tauri::async_runtime::spawn_blocking(crate::platform::configure_shortcut).await.map_err(|e| e.to_string())?
}

/// Linux/Wayland: ask the desktop again for permission to press keys (paste).
#[tauri::command(rename_all = "snake_case")]
pub async fn input_permission_request() -> R<()> {
    tauri::async_runtime::spawn_blocking(crate::platform::request_input_permission).await.map_err(|e| e.to_string())?
}

#[tauri::command(rename_all = "snake_case")]
pub fn pause_toggle(app: AppHandle) -> bool {
    crate::toggle_pause(&app)
}

#[tauri::command(rename_all = "snake_case")]
pub fn dictate_toggle(app: AppHandle, st: State<'_, AppState>) {
    if st.session.lock().unwrap().is_some() {
        pipeline::stop_and_process(&app);
    } else if !st.busy.load(Ordering::SeqCst) {
        pipeline::start(&app);
    }
}

// ------------------------------------------------------------------ stats

fn rows(st: &AppState) -> Vec<stats::Row> {
    st.db
        .lock()
        .unwrap()
        .all_dictations()
        .into_iter()
        .map(|d| {
            let (day, hour) = local_day_hour(d.ts);
            stats::Row {
                day,
                hour,
                app: d.app,
                speaker: d.speaker,
                words: d.words,
                duration_ms: d.duration_ms,
                total_ms: d.latency.total,
                fillers: d.fillers,
                final_text: d.final_text,
                change_rate: d.change_rate,
                edited_words: d.edited_words,
            }
        })
        .collect()
}

fn compute_stats(st: &AppState, range: Option<u32>) -> stats::Stats {
    let (today, _) = local_day_hour(now_ms());
    let wpm = st.settings.lock().unwrap().typing_wpm;
    stats::compute(&rows(st), today, stats::weekday(today), range, wpm)
}

#[tauri::command(rename_all = "snake_case")]
pub fn stats(st: State<'_, AppState>, range: Option<String>) -> stats::Stats {
    let r = match range.as_deref() {
        Some("week") => Some(7),
        Some("30d") | None => Some(30),
        Some("year") => Some(365),
        _ => None,
    };
    compute_stats(&st, r)
}

#[tauri::command(rename_all = "snake_case")]
pub fn home_data(st: State<'_, AppState>) -> Value {
    let s = compute_stats(&st, Some(30));
    let recent = st.db.lock().unwrap().history(&HistoryQuery { limit: Some(5), ..Default::default() });
    let settings = st.settings.lock().unwrap().clone();
    let (today, _) = local_day_hour(now_ms());
    json!({
        "user_name": settings.user_name,
        "today": today,
        "stats": s,
        "recent": recent,
        "hotkey": crate::platform::hotkey_label_override().unwrap_or_else(|| settings.hotkey_label()),
        "mode": settings.mode,
        "paused": settings.paused,
        "layers": models_summary(&st),
        "latency": *st.last_latency.lock().unwrap(),
    })
}

fn models_summary(st: &AppState) -> Value {
    let s = st.settings.lock().unwrap().clone();
    json!({
        "stt": models::is_ready(&st.models_dir, &models::STT),
        "speaker": models::is_ready(&st.models_dir, &models::SPEAKER),
        "llm": models::is_ready(&st.models_dir, models::llm_for(&s.llm_size)),
        "layers": s.layers,
        "compute": "CPU",
    })
}

// ------------------------------------------------------------------ history

#[tauri::command(rename_all = "snake_case")]
pub fn history_list(st: State<'_, AppState>, query: HistoryQuery) -> Vec<Dictation> {
    st.db.lock().unwrap().history(&query)
}

#[tauri::command(rename_all = "snake_case")]
pub fn history_apps(st: State<'_, AppState>) -> Vec<(String, i64)> {
    st.db.lock().unwrap().apps()
}

#[tauri::command(rename_all = "snake_case")]
pub fn history_get(st: State<'_, AppState>, id: i64) -> Option<Dictation> {
    st.db.lock().unwrap().get_dictation(id)
}

#[tauri::command(rename_all = "snake_case")]
pub fn history_delete(st: State<'_, AppState>, id: i64) {
    st.db.lock().unwrap().delete_dictation(id);
    let _ = std::fs::remove_file(st.audio_dir.join(format!("{id}.wav")));
}

#[tauri::command(rename_all = "snake_case")]
pub fn history_clear(st: State<'_, AppState>) {
    st.db.lock().unwrap().clear_history();
    if let Ok(rd) = std::fs::read_dir(&st.audio_dir) {
        for e in rd.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[tauri::command(rename_all = "snake_case")]
pub fn history_reinsert(app: AppHandle, st: State<'_, AppState>, id: i64) -> R<()> {
    let d = st.db.lock().unwrap().get_dictation(id).ok_or("Not found")?;
    pipeline::reinsert(&app, d.edited_text.unwrap_or(d.final_text));
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn history_reclean(app: AppHandle, id: i64, style: String) -> R<Dictation> {
    tauri::async_runtime::spawn_blocking(move || pipeline::reclean(&app, id, text::Style::parse(&style))).await.map_err(|e| e.to_string())?
}

/// The user corrected a dictation: store it, count edited words for accuracy,
/// and teach the speaker's profile the word-level fixes.
#[tauri::command(rename_all = "snake_case")]
pub fn history_edit(st: State<'_, AppState>, id: i64, content: String) -> R<Dictation> {
    let db = st.db.lock().unwrap();
    let d = db.get_dictation(id).ok_or("Not found")?;
    let ops = text::diff_words(&d.final_text, &content);
    let edited = ops.iter().filter(|o| matches!(o, text::DiffOp::Del(_) | text::DiffOp::Ins(_))).count() as u32;
    db.set_edit(id, &content, edited.min(d.words.max(1)))?;
    if let Some(sid) = d.speaker_id {
        if let Some(sp) = db.speaker(sid) {
            let mut c = sp.corrections.clone();
            for (from, to) in text::learn_corrections(&d.final_text, &content) {
                c.retain(|(f, _)| *f != from);
                c.push((from, to));
            }
            if c.len() > 200 {
                c.drain(0..c.len() - 200);
            }
            db.set_corrections(sid, &c);
        }
    }
    db.get_dictation(id).ok_or_else(|| "Not found".into())
}

#[tauri::command(rename_all = "snake_case")]
pub fn history_audio(st: State<'_, AppState>, id: i64) -> R<String> {
    let bytes = std::fs::read(st.audio_dir.join(format!("{id}.wav"))).map_err(|_| "No audio saved for this dictation".to_string())?;
    Ok(format!("data:audio/wav;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

#[tauri::command(rename_all = "snake_case")]
pub fn copy_text(content: String) -> R<()> {
    crate::platform::copy_text(&content)
}

// ------------------------------------------------------------------ speakers

#[tauri::command(rename_all = "snake_case")]
pub fn speakers_list(st: State<'_, AppState>) -> Value {
    let db = st.db.lock().unwrap();
    let speakers = db.speakers();
    let counts = db.speaker_word_counts();
    let dict = db.dictionary();
    let unknowns = db.unknowns();
    let list: Vec<Value> = speakers
        .iter()
        .map(|s| {
            let (words, dictations) = counts.iter().find(|c| c.0 == s.id).map(|c| (c.1, c.2)).unwrap_or((0, 0));
            let vocab: Vec<&String> = dict.iter().filter(|e| e.speaker_id == Some(s.id) && e.kind == "word").map(|e| &e.key).collect();
            let mins = s.learned_secs / 60.0;
            let (level, progress, to_next) = voice::adaptation_level(mins);
            json!({
                "id": s.id, "name": s.name, "color": s.color, "is_me": s.is_me, "samples": s.samples,
                "learned_min": mins, "level": level, "progress": progress, "to_next_min": to_next,
                "style": s.style, "corrections": s.corrections.len(), "vocab": vocab,
                "words": words, "dictations": dictations, "last_used": s.last_used,
            })
        })
        .collect();
    let unknown: Vec<Value> = unknowns.iter().map(|u| json!({ "id": u.id, "count": u.count, "first_ts": u.first_ts, "last_ts": u.last_ts, "last_dictation": u.last_dictation })).collect();
    let set = st.settings.lock().unwrap();
    let focus_on = match set.focus_voice.as_str() {
        "on" => true,
        "off" => false,
        _ => !speakers.is_empty(),
    };
    json!({ "speakers": list, "unknown": unknown, "auto": set.auto_speaker, "focus": { "on": focus_on, "level": set.focus_level, "dropped_secs": set.focus_dropped_secs, "enrolled": !speakers.is_empty() } })
}

#[tauri::command(rename_all = "snake_case")]
pub fn speaker_rename(st: State<'_, AppState>, id: i64, name: String) {
    st.db.lock().unwrap().rename_speaker(id, name.trim());
}

#[tauri::command(rename_all = "snake_case")]
pub fn speaker_delete(st: State<'_, AppState>, id: i64) {
    st.db.lock().unwrap().delete_speaker(id);
}

#[tauri::command(rename_all = "snake_case")]
pub fn speaker_style(st: State<'_, AppState>, id: i64, style: String) {
    st.db.lock().unwrap().set_speaker_style(id, &style);
}

#[tauri::command(rename_all = "snake_case")]
pub fn speaker_set_me(st: State<'_, AppState>, id: i64) {
    st.db.lock().unwrap().set_me(id);
}

#[tauri::command(rename_all = "snake_case")]
pub fn speaker_merge(st: State<'_, AppState>, from: i64, into: i64) -> R<()> {
    let db = st.db.lock().unwrap();
    let (a, b) = (db.speaker(from).ok_or("Not found")?, db.speaker(into).ok_or("Not found")?);
    let c = voice::centroid(&[b.centroid.clone(), a.centroid.clone()]).unwrap_or(b.centroid.clone());
    db.update_speaker_voice(into, &c, a.samples + b.samples, a.learned_secs + b.learned_secs, now_ms());
    db.merge_speakers(from, into);
    Ok(())
}

/// "Name this voice": make an unknown voice a speaker, or fold it into an existing one.
#[tauri::command(rename_all = "snake_case")]
pub fn unknown_name(st: State<'_, AppState>, id: i64, name: Option<String>, into: Option<i64>) -> R<i64> {
    let db = st.db.lock().unwrap();
    let u = db.unknowns().into_iter().find(|u| u.id == id).ok_or("Not found")?;
    let sid = match into {
        Some(sid) => {
            let s = db.speaker(sid).ok_or("Not found")?;
            let c = voice::adapt(&s.centroid, &u.centroid, s.samples, 50);
            db.update_speaker_voice(sid, &c, s.samples + u.count, s.learned_secs, now_ms());
            sid
        }
        None => {
            let n = name.unwrap_or_default();
            let n = if n.trim().is_empty() { "New speaker".to_string() } else { n.trim().to_string() };
            let color = COLORS[db.speakers().len() % COLORS.len()];
            db.add_speaker(&n, color, false, &u.centroid, u.count, 0.0, now_ms())?
        }
    };
    if let Some(did) = u.last_dictation {
        let name = db.speaker(sid).map(|s| s.name).unwrap_or_default();
        db.set_speaker_for(did, sid, &name);
    }
    db.delete_unknown(id);
    Ok(sid)
}

#[tauri::command(rename_all = "snake_case")]
pub fn unknown_ignore(st: State<'_, AppState>, id: i64) {
    st.db.lock().unwrap().delete_unknown(id);
}

// ------------------------------------------------------------------ enrollment

fn meter(app: &AppHandle, live: audio::Live, stop: Arc<AtomicBool>) {
    let app = app.clone();
    std::thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            let _ = app.emit("halo://level", live.level(60));
            std::thread::sleep(Duration::from_millis(33));
        }
    });
}

#[tauri::command(rename_all = "snake_case")]
pub fn enroll_start(app: AppHandle, st: State<'_, AppState>) -> R<()> {
    let mic = st.settings.lock().unwrap().mic.clone();
    let mut e = st.enroll.lock().unwrap();
    if let Some(old) = e.rec.take() {
        let _ = old.stop();
    }
    if let Some(s) = e.stop.take() {
        s.store(true, Ordering::SeqCst);
    }
    let rec = audio::Recorder::start(mic)?;
    let stop = Arc::new(AtomicBool::new(false));
    meter(&app, rec.live.clone(), stop.clone());
    e.rec = Some(rec);
    e.stop = Some(stop);
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub async fn enroll_stop(app: AppHandle) -> R<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<AppState>();
        let (rec, stop) = {
            let mut e = st.enroll.lock().unwrap();
            (e.rec.take(), e.stop.take())
        };
        if let Some(s) = stop {
            s.store(true, Ordering::SeqCst);
        }
        let rec = rec.ok_or("Not recording")?;
        let samples = rec.stop()?;
        let secs = samples.len() as f64 / 16_000.0;
        if audio::is_silent(&samples) || secs < 1.2 {
            return Ok(json!({ "ok": false, "reason": "Too short or too quiet. Try that line again.", "seconds": secs }));
        }
        let heard = if st.stt.is_loaded() { st.stt.transcribe(&samples).unwrap_or_default() } else { String::new() };
        let emb = st.spk.embed(&samples)?;
        let Some(emb) = emb else { return Ok(json!({ "ok": false, "reason": "Couldn't get a clear sample. Try again.", "seconds": secs })) };
        let mut e = st.enroll.lock().unwrap();
        e.embs.push(emb);
        e.secs += secs;
        Ok(json!({ "ok": true, "seconds": secs, "heard": heard, "count": e.embs.len() }))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command(rename_all = "snake_case")]
pub fn enroll_finish(st: State<'_, AppState>, name: String, speaker_id: Option<i64>, is_me: bool) -> R<i64> {
    let (embs, secs) = {
        let mut e = st.enroll.lock().unwrap();
        (std::mem::take(&mut e.embs), std::mem::replace(&mut e.secs, 0.0))
    };
    let c = voice::centroid(&embs).ok_or("No voice samples recorded")?;
    let db = st.db.lock().unwrap();
    match speaker_id {
        Some(id) => {
            let s = db.speaker(id).ok_or("Not found")?;
            let merged = voice::centroid(&[s.centroid.clone(), c]).unwrap_or_default();
            db.update_speaker_voice(id, &merged, s.samples + embs.len() as u32, s.learned_secs + secs, now_ms());
            Ok(id)
        }
        None => {
            let color = COLORS[db.speakers().len() % COLORS.len()];
            let n = if name.trim().is_empty() { "Me".to_string() } else { name.trim().to_string() };
            db.add_speaker(&n, color, is_me || db.speakers().is_empty(), &c, embs.len() as u32, secs, now_ms())
        }
    }
}

#[tauri::command(rename_all = "snake_case")]
pub fn enroll_cancel(st: State<'_, AppState>) {
    let mut e = st.enroll.lock().unwrap();
    if let Some(s) = e.stop.take() {
        s.store(true, Ordering::SeqCst);
    }
    if let Some(r) = e.rec.take() {
        std::thread::spawn(move || {
            let _ = r.stop();
        });
    }
    e.embs.clear();
    e.secs = 0.0;
}

// ------------------------------------------------------------------ dictionary

#[tauri::command(rename_all = "snake_case")]
pub fn dict_list(st: State<'_, AppState>) -> Vec<DictEntry> {
    st.db.lock().unwrap().dictionary()
}

#[tauri::command(rename_all = "snake_case")]
pub fn dict_save(st: State<'_, AppState>, entry: DictEntry) -> R<i64> {
    if entry.key.trim().is_empty() {
        return Err("Enter a word or phrase".into());
    }
    st.db.lock().unwrap().dict_upsert(&entry)
}

#[tauri::command(rename_all = "snake_case")]
pub fn dict_delete(st: State<'_, AppState>, id: i64) {
    st.db.lock().unwrap().dict_delete(id);
}

// ------------------------------------------------------------------ models

#[tauri::command(rename_all = "snake_case")]
pub fn models_status(st: State<'_, AppState>) -> Value {
    let s = st.settings.lock().unwrap().clone();
    let current = *st.dl_current.lock().unwrap();
    let queued: Vec<&str> = st.dl_queue.lock().unwrap().iter().copied().collect();
    let list: Vec<Value> = models::ALL
        .iter()
        .map(|m| {
            let loaded = match m.id {
                "stt" => st.stt.is_loaded(),
                "speaker" => st.spk.is_loaded(),
                _ => st.llm.is_loaded() && st.llm.path() == models::dest_path(&st.models_dir, m),
            };
            json!({
                "id": m.id, "name": m.name, "size": m.size,
                "ready": models::is_ready(&st.models_dir, m),
                "partial": models::partial_bytes(&st.models_dir, m),
                "disk": models::disk_bytes(&st.models_dir, m),
                "loaded": loaded,
                "downloading": current == Some(m.id),
                "queued": queued.contains(&m.id),
            })
        })
        .collect();
    json!({
        "models": list, "llm_size": s.llm_size, "layers": s.layers,
        "speed": s.speed, "speed_effective": crate::pipeline::speed_mode(&st, &s).as_str(), "tier": *st.tier.lock().unwrap(), "hw": st.hw_measured.lock().unwrap().clone(),
        "latency": *st.last_latency.lock().unwrap(), "compute": "CPU",
        "threads": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4),
        "models_dir": st.models_dir.to_string_lossy(),
    })
}

/// Queue downloads; one worker thread fetches them in order.
#[tauri::command(rename_all = "snake_case")]
pub fn model_download(app: AppHandle, st: State<'_, AppState>, ids: Vec<String>) -> R<()> {
    {
        let mut q = st.dl_queue.lock().unwrap();
        for id in ids {
            let spec = models::by_id(&id).ok_or(format!("Unknown model {id}"))?;
            if !q.contains(&spec.id) && *st.dl_current.lock().unwrap() != Some(spec.id) {
                q.push_back(spec.id);
            }
        }
    }
    if st.dl_current.lock().unwrap().is_some() {
        return Ok(());
    }
    st.dl_cancel.store(false, Ordering::SeqCst);
    std::thread::spawn(move || {
        let st = app.state::<AppState>();
        loop {
            let next = st.dl_queue.lock().unwrap().pop_front();
            let Some(id) = next else { break };
            *st.dl_current.lock().unwrap() = Some(id);
            let spec = models::by_id(id).unwrap();
            let r = models::fetch(&app, &st.models_dir, spec, &st.dl_cancel);
            *st.dl_current.lock().unwrap() = None;
            if r.is_err() && st.dl_cancel.load(Ordering::SeqCst) {
                st.dl_queue.lock().unwrap().clear();
                break;
            }
        }
        *st.dl_current.lock().unwrap() = None;
        crate::warm(&app);
    });
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub fn model_cancel(st: State<'_, AppState>) {
    st.dl_cancel.store(true, Ordering::SeqCst);
}

#[tauri::command(rename_all = "snake_case")]
pub fn model_delete(app: AppHandle, st: State<'_, AppState>, id: String) -> R<()> {
    let spec = models::by_id(&id).ok_or("Unknown model")?;
    match spec.id {
        "stt" => st.stt.unload(),
        "speaker" => {}
        _ => {
            if st.llm.path() == models::dest_path(&st.models_dir, spec) {
                st.llm.unload();
            }
        }
    }
    models::delete(&st.models_dir, spec);
    let _ = app.emit("halo://models-changed", ());
    Ok(())
}

// ------------------------------------------------------------------ microphone

#[tauri::command(rename_all = "snake_case")]
pub fn mic_list() -> Value {
    json!({ "devices": audio::list_devices(), "default": audio::default_device() })
}

#[tauri::command(rename_all = "snake_case")]
pub fn mic_test_start(app: AppHandle, st: State<'_, AppState>, device: Option<String>) -> R<()> {
    let mut g = st.mic_test.lock().unwrap();
    if let Some((r, s)) = g.take() {
        s.store(true, Ordering::SeqCst);
        let _ = r.stop();
    }
    let dev = device.or_else(|| st.settings.lock().unwrap().mic.clone());
    let rec = audio::Recorder::start(dev)?;
    let stop = Arc::new(AtomicBool::new(false));
    meter(&app, rec.live.clone(), stop.clone());
    *g = Some((rec, stop));
    Ok(())
}

#[tauri::command(rename_all = "snake_case")]
pub fn mic_test_stop(st: State<'_, AppState>) {
    if let Some((r, s)) = st.mic_test.lock().unwrap().take() {
        s.store(true, Ordering::SeqCst);
        std::thread::spawn(move || {
            let _ = r.stop();
        });
    }
}

// ------------------------------------------------------------------ overlay

#[tauri::command(rename_all = "snake_case")]
pub fn overlay_hitbox(st: State<'_, AppState>, x: f64, y: f64, w: f64, h: f64, interactive: bool) {
    *st.overlay.hitbox.lock().unwrap() = (x, y, w, h);
    st.overlay.interactive.store(interactive, Ordering::SeqCst);
}

#[tauri::command(rename_all = "snake_case")]
pub fn overlay_info(app: AppHandle) -> crate::overlay::Info {
    crate::overlay::info(&app)
}

/// Tight mode (Linux X11): the page moves, sizes and shapes the pill window.
#[tauri::command(rename_all = "snake_case")]
pub fn overlay_frame(app: AppHandle, x: f64, y: f64, w: f64, h: f64, shapes: Vec<[f64; 5]>) {
    crate::overlay::frame(&app, crate::overlay::Frame { x, y, w, h, shapes });
}

#[tauri::command(rename_all = "snake_case")]
pub fn overlay_drag(app: AppHandle, active: bool) {
    crate::overlay::drag(&app, active);
}

#[tauri::command(rename_all = "snake_case")]
pub fn overlay_save_pos(app: AppHandle, st: State<'_, AppState>, edge: String, pos: f64) -> R<()> {
    let mut s = st.settings.lock().unwrap();
    s.pill_edge = edge;
    s.pill_pos = pos.clamp(0.0, 1.0);
    s.save(&st.settings_path)?;
    let v = serde_json::to_value(&*s).unwrap_or_default();
    drop(s);
    let _ = app.emit_to("main", "halo://settings", v);
    Ok(())
}
