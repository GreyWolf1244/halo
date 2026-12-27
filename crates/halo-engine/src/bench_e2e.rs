//! halo-bench e2e: the user's whole wait, key release -> text in the field.
//!
//! Default settings, as a user has them: Auto speed tier, "Focus on my
//! voice" on with an enrolled voice (bench/mix: 8 LibriSpeech speakers, each
//! enrolled from 4 utterances the way onboarding does it), cleanup as Auto
//! picks, live preview and live speaker chip running while the key is held.
//! Takes are the enrolled speaker's own (other) utterances, joined with
//! 0.35 s gaps into ~3, ~8, ~15 and ~30 s dictations, released after a 1 s
//! pause or right after the last word, played in real time.
//!
//! Stages (ms after release): finish (voice detector catch-up + input build
//! + any wait for the speculative pass), speech model (miss path), focus wait
//! (the last windows' speaker check), cleanup, punctuation, then the insert:
//! the app's insert stage into a real text field (bench_insert.rs) until the
//! field holds the whole text.
//!
//!   halo-bench e2e --models DIR --llm FILE --mix bench/mix --out FILE [--label L]
//!                  [--speakers 8] [--offcheck 2] [--insert v021|new]

use super::bench_insert::{Field, InsertPath, InsertTiming};
use super::*;

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct E2e {
    pub id: String,
    pub secs: f64,
    pub pause: bool,
    pub finish: f64,
    pub tachys_wait: f64,
    pub hit: bool,
    pub stt: f64,
    pub focus_wait: f64,
    pub focus_at_release: bool,
    /// Speech-model chunks in the take, and how many were done before release.
    pub chunks: u32,
    pub chunks_ready: u32,
    pub clean: f64,
    pub llm_ran: bool,
    pub llm_fallback: bool,
    pub punct: f64,
    /// release -> final text ready (before the insert stage)
    pub text_ready: f64,
    pub insert: InsertTiming,
    /// release -> the field holds the whole text
    pub total: f64,
    pub text: String,
}

/// One dictation, as the app runs it (pipeline.rs: start / stop_and_process / process).
#[allow(clippy::too_many_arguments)]
pub fn take(e: &Eng, vadm: &Path, clip: &[f32], quiet: f32, seed: u64, speculate: bool, field: Option<&mut Field>, path: InsertPath) -> E2e {
    audio_env(true);
    e.llm.clear_memo();
    e.stt.clear_memo();
    let mut a = clip.to_vec();
    a.extend(room_noise((quiet * 16_000.0) as usize, seed));
    let native = upsample(&a);
    let live = audio::Live { buf: Arc::new(Mutex::new(Vec::new())), rate: MIC_RATE };
    let tach = tachys::Tachys::new(live.clone(), Some(vadm), spec_runner(e), speculate, e.focus.clone(), e.chunk, (e.chunk > 0.0).then(|| e.stt.clone()));
    tach.watch();
    let stop = Arc::new(AtomicBool::new(false));
    // Live preview + live speaker chip (app: auto_speaker on, a voice enrolled).
    let chip = live_threads(e, &live, &tach, &stop, path == InsertPath::V021);
    let mut field = field;
    if let Some(f) = field.as_deref_mut() {
        f.clear();
    }
    feed(&live, &native);
    let release = Instant::now();
    stop.store(true, Ordering::SeqCst);
    let samples = std::mem::take(&mut *live.buf.lock().unwrap());
    let mut r = E2e { secs: clip.len() as f64 / 16_000.0, pause: quiet > 0.0, ..Default::default() };
    // v0.2.2: the focused field is looked up at release, beside the speech model.
    let pre = if path == InsertPath::New && field.is_some() {
        Some(std::thread::spawn(|| {
            let t = Instant::now();
            let f = Field::focus_info();
            (f, ms(t))
        }))
    } else {
        None
    };
    let t = Instant::now();
    let (input, pending, heard, outcome) = tach.finish(&samples);
    r.finish = ms(t);
    r.tachys_wait = outcome.waited_ms;
    r.hit = heard.is_some();
    r.focus_at_release = matches!(pending, Pending::Running(..));
    r.chunks = outcome.chunks;
    r.chunks_ready = outcome.chunks_ready;
    let t = Instant::now();
    let h = match heard {
        Some(h) => h,
        None => core::hear_input(&e.stt, if e.spk_release { Some(&e.spk) } else { None }, &input, true).unwrap_or_default(),
    };
    r.stt = ms(t);
    let (gate, waited) = pending.wait();
    r.focus_wait = waited;
    let raw = match &gate {
        Some(g) => {
            let t = g.apply(&h);
            if t.trim().is_empty() {
                h.raw.clone()
            } else {
                t
            }
        }
        None => h.raw.clone(),
    };
    let t = Instant::now();
    let cmd = text::apply_voice_commands(&raw, &[]);
    let (mut working, _) = text::correct_vocabulary(&cmd.text, &[], &HashMap::new());
    let style = Style::Casual;
    if e.mode.llm() && !working.trim().is_empty() && wants_llm(&working) {
        r.llm_ran = true;
        let req = llm::Request { text: &working, style, app: "Text Editor", vocab: &[], fixes: &[] };
        let budget = match path {
            InsertPath::V021 => e.mode.llm_budget_ms().map(Duration::from_millis),
            InsertPath::New => hw::cleanup_budget(e.mode, release.elapsed()),
        };
        match budget {
            None => {
                if let Ok(c) = e.llm.cleanup(&req) {
                    working = c;
                }
            }
            Some(b) => match e.llm.cleanup_within(&req, b) {
                llm::Within::Done(c) => working = c,
                _ => r.llm_fallback = true,
            },
        }
    }
    working = text::strip_fillers(&working);
    r.clean = ms(t);
    let t = Instant::now();
    working = text::grammar_check(&working, style).text;
    working = text::restore_caps(&working, &cmd.caps);
    let final_text = working.trim_matches(' ').to_string();
    r.punct = ms(t);
    r.text_ready = ms(release);
    let pre = pre.and_then(|h| h.join().ok());
    if let (Some(f), false) = (field, final_text.is_empty()) {
        r.insert = f.insert(&final_text, path, pre);
        r.total = r.text_ready + r.insert.visible_ms;
    } else {
        r.total = r.text_ready;
    }
    r.text = final_text;
    let _ = chip.join();
    r
}

/// The app's live preview and live speaker chip (pipeline.rs start()).
/// `chip_embeds`: v0.2.1's chip embeds the last 6 s every 2.5 s; v0.2.2's
/// reads Focus on my voice's newest window instead (no extra work).
fn live_threads(e: &Eng, live: &audio::Live, tach: &Arc<tachys::Tachys<core::Heard>>, stop: &Arc<AtomicBool>, chip_embeds: bool) -> std::thread::JoinHandle<()> {
    let (live, stop, stt, spk, tach) = (live.clone(), stop.clone(), e.stt.clone(), e.spk.clone(), tach.clone());
    let (secs, every) = e.partials;
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        let mut seen = 0;
        let mut last_spk = Instant::now() - Duration::from_secs(10);
        while !stop.load(Ordering::SeqCst) {
            let ep = tach.voice_epoch();
            if stt.is_loaded() && !tach.busy() && ep != seen {
                seen = ep;
                let snap = live.snapshot_16k(secs);
                let _ = stt.try_transcribe(&snap);
            }
            if live.seconds() >= 1.6 && last_spk.elapsed() > Duration::from_millis(2500) && spk.is_loaded() && !tach.busy() {
                last_spk = Instant::now();
                if chip_embeds || !tach.has_focus() {
                    let snap = live.snapshot_16k(6.0);
                    let _ = spk.try_embed(&snap);
                } else {
                    let _ = tach.focus_latest();
                }
            }
            std::thread::sleep(Duration::from_millis(every));
        }
    })
}


/// A speaker's dictation of about `target` seconds: their test utterances in
/// turn, 0.35 s apart (the ~3 s one is their shortest utterance).
fn build_take(dir: &Path, clips: &[String], target: f64, rot: usize) -> (Vec<f32>, Vec<String>) {
    let ld = |id: &str| read_flac(&dir.join("clips").join(format!("{id}.flac")));
    if target <= 4.0 {
        let mut best: Option<(Vec<f32>, String)> = None;
        for c in clips {
            let a = ld(c);
            if best.as_ref().map(|b| a.len() < b.0.len()).unwrap_or(true) {
                best = Some((a, c.clone()));
            }
        }
        let (a, c) = best.unwrap();
        return (a, vec![c]);
    }
    let mut out: Vec<f32> = vec![];
    let mut ids = vec![];
    let mut k = rot;
    while (out.len() as f64) / 16_000.0 < target - 1.0 {
        if !out.is_empty() {
            out.extend(std::iter::repeat(0.0f32).take(5_600));
        }
        let c = &clips[k % clips.len()];
        out.extend(ld(c));
        ids.push(c.clone());
        k += 1;
    }
    (out, ids)
}

fn pctl(v: &[f64], p: f64) -> f64 {
    let v: Vec<f64> = v.iter().cloned().filter(|x| x.is_finite()).collect();
    round1(pct(&v, p))
}

fn dist(v: &[f64]) -> Value {
    let ok = v.iter().filter(|x| x.is_finite() && **x < 1500.0).count();
    json!({ "n": v.len(), "p50": pctl(v, 50.0), "p80": pctl(v, 80.0), "p95": pctl(v, 95.0), "max": pctl(v, 100.0), "under_1500_pct": round1(100.0 * ok as f64 / v.len().max(1) as f64) })
}

fn breakdown(rs: &[&E2e]) -> Value {
    let col = |f: &dyn Fn(&E2e) -> f64| -> Value { dist(&rs.iter().map(|r| f(r)).collect::<Vec<_>>()) };
    json!({
        "total": col(&|r| r.total),
        "text_ready": col(&|r| r.text_ready),
        "finish": col(&|r| r.finish),
        "tachys_wait": col(&|r| r.tachys_wait),
        "stt": col(&|r| r.stt),
        "focus_wait": col(&|r| r.focus_wait),
        "clean": col(&|r| r.clean),
        "punct": col(&|r| r.punct),
        "insert": col(&|r| r.insert.visible_ms),
        "insert_focus": col(&|r| r.insert.focus_ms),
        "insert_settle": col(&|r| r.insert.settle_ms),
        "insert_inject": col(&|r| r.insert.inject_ms),
        "hits": rs.iter().filter(|r| r.hit).count(),
        "llm_ran": rs.iter().filter(|r| r.llm_ran).count(),
        "llm_fallback": rs.iter().filter(|r| r.llm_fallback).count(),
        "focus_at_release": rs.iter().filter(|r| r.focus_at_release).count(),
        "chunks": rs.iter().map(|r| r.chunks).sum::<u32>(),
        "chunks_ready": rs.iter().map(|r| r.chunks_ready).sum::<u32>(),
        "typed": rs.iter().filter(|r| r.insert.method == "typed").count(),
        "pasted": rs.iter().filter(|r| r.insert.method == "pasted").count(),
        "insert_ok": rs.iter().filter(|r| r.insert.ok).count(),
        "chars_p50": pctl(&rs.iter().map(|r| r.insert.chars as f64).collect::<Vec<_>>(), 50.0),
        "secs_mean": round1(rs.iter().map(|r| r.secs).sum::<f64>() / rs.len().max(1) as f64),
    })
}

pub fn main(a: &Args) {
    let path = if a.insert == "v021" { InsertPath::V021 } else { InsertPath::New };
    let (enroll, takes) = load_mix(&a.mix_dir);
    let vadm = vad_model();
    let mut e = make_eng(a, PathKind::New);
    let (load, tier) = warm(&e).join().unwrap();
    e.mode = resolve_mode(tier);
    let tier = tier.unwrap_or_else(|| hw::detect().static_tier());
    e.partials = hw::partials(tier);
    // v0.2.1 had no chunking; HALO_CHUNK_SECS overrides either way.
    e.chunk = if path == InsertPath::V021 && std::env::var_os("HALO_CHUNK_SECS").is_none() { 0.0 } else { hw::chunk_secs(tier) };
    let mut profiles: HashMap<String, Vec<f32>> = HashMap::new();
    for (s, ids) in &enroll {
        let embs: Vec<Vec<f32>> = ids.iter().filter_map(|id| e.spk.embed(&read_flac(&a.mix_dir.join("clips").join(format!("{id}.flac")))).ok().flatten()).collect();
        profiles.insert(s.clone(), halo_core::voice::centroid(&embs).expect("enrollment"));
    }
    let mut tests: Vec<(String, Vec<String>)> = vec![];
    for t in takes.iter().filter(|t| t.kind == "clean") {
        let clip = t.id.trim_start_matches("clean-").to_string();
        match tests.iter_mut().find(|(s, _)| *s == t.target) {
            Some((_, v)) => v.push(clip),
            None => tests.push((t.target.clone(), vec![clip])),
        }
    }
    eprintln!("[e2e] hw {:?} tier {tier:?} mode {:?} partials {:?} insert {path:?} speakers {} load {load}", hw::detect(), e.mode, e.partials, tests.len());

    let mut field = match Field::open() {
        Ok(f) => Some(f),
        Err(err) => {
            eprintln!("[e2e] no text field ({err}): insert not measured");
            None
        }
    };
    let mut out = json!({ "label": a.label, "os": std::env::consts::OS, "hw": hw::detect(), "tier": tier, "mode": e.mode, "path": format!("{path:?}"), "chunk_secs": e.chunk, "field": field.is_some() });

    // Insert alone: v0.2.1 typing / paste vs v0.2.2's, by text length.
    if let Some(f) = field.as_mut() {
        let words: Vec<String> = takes.iter().filter(|t| t.kind == "clean").flat_map(|t| t.refr.split_whitespace().map(|w| w.to_lowercase()).collect::<Vec<_>>()).collect();
        let mut probe = serde_json::Map::new();
        for n in [40usize, 120, 240, 480] {
            let mut s = String::from("I");
            let mut i = 0;
            while s.len() < n {
                s.push(' ');
                s.push_str(&words[i % words.len()]);
                i += 1;
            }
            s.push('.');
            let mut row = serde_json::Map::new();
            for (k, paste, fast) in [("type_v021", false, false), ("type_fast", false, true), ("paste_v021", true, false), ("paste_fast", true, true)] {
                let v: Vec<InsertTiming> = (0..3).map(|_| f.raw(&s, paste, fast)).collect();
                let vis: Vec<f64> = v.iter().map(|x| x.visible_ms).collect();
                row.insert(k.into(), json!({ "visible_p50": pctl(&vis, 50.0), "visible_max": pctl(&vis, 100.0), "inject_p50": pctl(&v.iter().map(|x| x.inject_ms).collect::<Vec<_>>(), 50.0), "ok": v.iter().all(|x| x.ok) }));
                eprintln!("[e2e] insert probe {n} chars {k}: visible {:?} ms ok {}", vis.iter().map(|x| x.round()).collect::<Vec<_>>(), v.iter().all(|x| x.ok));
            }
            probe.insert(format!("{}", s.chars().count()), Value::Object(row));
        }
        // The focused-field lookup alone (what the insert stage starts with).
        let fl: Vec<f64> = (0..5)
            .map(|_| {
                let t = Instant::now();
                let _ = Field::focus_info();
                ms(t)
            })
            .collect();
        out["focus_lookup_ms"] = dist(&fl);
        out["insert_probe"] = Value::Object(probe);
    }

    let mut all: Vec<E2e> = vec![];
    let mut mism = vec![];
    for (si, (spk, clips)) in tests.iter().take(a.speakers).enumerate() {
        e.focus = Some(FocusCfg { spk: e.spk.clone(), profiles: vec![profiles[spk].clone()], sens: Sensitivity::Normal, lite: hw::detect().low_core() });
        for (di, target) in [3.0f64, 8.0, 15.0, 30.0].into_iter().enumerate() {
            let (audio, ids) = build_take(&a.mix_dir, clips, target, si + di);
            for quiet in [1.0f32, 0.0] {
                let seed = 7000 + (si * 10 + di) as u64 * 2 + quiet as u64;
                let mut r = take(&e, &vadm, &audio, quiet, seed, true, field.as_mut(), path);
                r.id = format!("{spk}-{}s-{}", target as u32, if quiet > 0.0 { "pause" } else { "nopause" });
                eprintln!(
                    "[e2e] {} ({:.1} s, {} clips): total {:.0} ms = ready {:.0} (finish {:.0} hit {} wait {:.0}, chunks {}/{}, stt {:.0}, focus {:.0}, clean {:.0}{}, punct {:.0}) + insert {:.0} ({} {} ch, focus {:.0}, settle {:.0}, inject {:.0}) ok {}",
                    r.id, r.secs, ids.len(), r.total, r.text_ready, r.finish, r.hit, r.tachys_wait, r.chunks_ready, r.chunks, r.stt, r.focus_wait, r.clean, if r.llm_ran { if r.llm_fallback { " llm-fallback" } else { " llm" } } else { "" }, r.punct, r.insert.visible_ms, r.insert.method, r.insert.chars, r.insert.focus_ms, r.insert.settle_ms, r.insert.inject_ms, r.insert.ok
                );
                if si < a.offcheck {
                    let off = take(&e, &vadm, &audio, quiet, seed, false, None, path);
                    if off.text != r.text && !off.llm_fallback && !r.llm_fallback {
                        eprintln!("[e2e] Tachys on/off MISMATCH {}: on {:?} off {:?}", r.id, r.text, off.text);
                        mism.push(json!({ "id": r.id, "on": r.text, "off": off.text }));
                    }
                }
                all.push(r);
            }
        }
    }
    let refs: Vec<&E2e> = all.iter().collect();
    out["all"] = breakdown(&refs);
    for p in [true, false] {
        let v: Vec<&E2e> = all.iter().filter(|r| r.pause == p).collect();
        out[if p { "pause_1s" } else { "no_pause" }] = breakdown(&v);
    }
    let mut by_len = serde_json::Map::new();
    for d in [3u32, 8, 15, 30] {
        let v: Vec<&E2e> = all.iter().filter(|r| r.id.contains(&format!("-{d}s-"))).collect();
        by_len.insert(format!("{d}s"), breakdown(&v));
    }
    out["by_length"] = Value::Object(by_len);
    out["tachys_mismatches"] = json!(mism);
    out["takes"] = serde_json::to_value(&all).unwrap();
    let p80 = out["all"]["total"]["p80"].as_f64().unwrap_or(f64::NAN);
    eprintln!("[e2e] ALL: total P50 {} P80 {} P95 {} ({}% under 1.5 s) | ready P80 {} insert P80 {} | target P80 < 1500: {}", out["all"]["total"]["p50"], p80, out["all"]["total"]["p95"], out["all"]["total"]["under_1500_pct"], out["all"]["text_ready"]["p80"], out["all"]["insert"]["p80"], p80 < 1500.0);
    std::fs::write(&a.out, serde_json::to_string_pretty(&out).unwrap()).unwrap();
    drop(field);
    std::process::exit(if mism.is_empty() { 0 } else { 1 });
}
