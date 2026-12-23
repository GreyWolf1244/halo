//! halo-bench: Halo's dictation timing probe and accuracy guard (CI).
//!
//! Drives the same engine code the app runs (halo-engine) with fixed audio
//! (40 LibriSpeech test-clean clips in bench/librispeech) and reports, per
//! pipeline mode, P50/P95 of:
//!   - release -> text for a take played in real time (mic stand-in at 48 kHz,
//!     live partials running as in the app), with and without a pause before
//!     the release,
//!   - the first press right after launch (models loading as the app's warm-up does),
//!   - a press after 30 s idle,
//!   - each stage (VAD, STT, speaker, LLM cleanup, punctuation),
//!   - the cleanup stage on dictation-style text (bench/cleanup.tsv),
//!   - press -> capture started on the machine's default microphone, if it has one.
//! and the word error rate on the 40 clips. Insert time is measured by the
//! app's own UI tests (it needs a desktop and a target app), not here.
//!
//! Usage: halo-bench --models DIR --llm FILE [--llm-alt FILE] --bench DIR --out FILE [--label L]

use halo_core::text::{self, Style};
use halo_engine::{audio, llm, speaker, stt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MIC_RATE: u32 = 48_000;

struct Args {
    models: PathBuf,
    llm: PathBuf,
    llm_alt: Option<PathBuf>,
    bench: PathBuf,
    out: PathBuf,
    label: String,
    takes: usize,
    idle_secs: u64,
}

fn args() -> Args {
    let mut a = Args { models: "models".into(), llm: PathBuf::new(), llm_alt: None, bench: "bench".into(), out: "bench-out.json".into(), label: "run".into(), takes: 12, idle_secs: 30 };
    let v: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < v.len() {
        let next = v.get(i + 1).cloned().unwrap_or_default();
        match v[i].as_str() {
            "--models" => a.models = next.into(),
            "--llm" => a.llm = next.into(),
            "--llm-alt" => a.llm_alt = Some(next.into()),
            "--bench" => a.bench = next.into(),
            "--out" => a.out = next.into(),
            "--label" => a.label = next,
            "--takes" => a.takes = next.parse().unwrap_or(12),
            "--idle" => a.idle_secs = next.parse().unwrap_or(30),
            other => panic!("unknown argument {other}"),
        }
        i += 2;
    }
    a
}

// ------------------------------------------------------------------ data

struct Clip {
    id: String,
    refr: String,
    audio: Vec<f32>, // 16 kHz
}

fn read_flac(p: &Path) -> Vec<f32> {
    let mut r = claxon::FlacReader::open(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let bits = r.streaminfo().bits_per_sample;
    let scale = (1u64 << (bits - 1)) as f32;
    r.samples().map(|s| s.unwrap() as f32 / scale).collect()
}

fn load_clips(bench: &Path) -> Vec<Clip> {
    let dir = bench.join("librispeech");
    let refs = std::fs::read_to_string(dir.join("refs.tsv")).expect("refs.tsv");
    refs.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let (id, t) = l.split_once('\t').unwrap();
            Clip { id: id.into(), refr: t.into(), audio: read_flac(&dir.join(format!("{id}.flac"))) }
        })
        .collect()
}

fn load_cleanup(bench: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(bench.join("cleanup.tsv"))
        .expect("cleanup.tsv")
        .lines()
        .filter(|l| !l.starts_with('#') && l.contains('\t'))
        .map(|l| {
            let (a, b) = l.split_once('\t').unwrap();
            (a.to_string(), b.to_string())
        })
        .collect()
}

// ------------------------------------------------------------------ metrics

fn norm_words(s: &str) -> Vec<String> {
    let s: String = s.to_lowercase().chars().map(|c| if c.is_alphanumeric() || c == '\'' { c } else { ' ' }).collect();
    s.split_whitespace().map(|w| w.trim_matches('\'').to_string()).filter(|w| !w.is_empty()).collect()
}

/// (errors, reference words)
fn word_errors(refr: &str, hyp: &str) -> (usize, usize) {
    let r = norm_words(refr);
    let h = norm_words(hyp);
    let mut prev: Vec<usize> = (0..=h.len()).collect();
    for i in 1..=r.len() {
        let mut cur = vec![i; h.len() + 1];
        for j in 1..=h.len() {
            let sub = prev[j - 1] + usize::from(r[i - 1] != h[j - 1]);
            cur[j] = sub.min(prev[j] + 1).min(cur[j - 1] + 1);
        }
        prev = cur;
    }
    (prev[h.len()], r.len())
}

fn pct(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let rank = ((p / 100.0) * s.len() as f64).ceil().max(1.0) as usize;
    s[rank.min(s.len()) - 1]
}

fn summary(v: &[f64]) -> Value {
    json!({ "n": v.len(), "p50": round1(pct(v, 50.0)), "p95": round1(pct(v, 95.0)), "min": round1(v.iter().cloned().fold(f64::INFINITY, f64::min)), "max": round1(v.iter().cloned().fold(0.0, f64::max)) })
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

// ------------------------------------------------------------------ engines

struct Eng {
    stt: Arc<stt::Stt>,
    spk: Arc<speaker::SpeakerId>,
    llm: Arc<llm::Llm>,
}

#[derive(Default, Clone)]
struct Stages {
    vad: f64,
    stt: f64,
    speaker: f64,
    llm: f64,
    punct: f64,
    resample: f64,
}

/// v0.1.6's release path (pipeline.rs `process`, layers on, one enrolled
/// voice, empty dictionary, casual style), stage by stage and in series.
fn legacy_core(e: &Eng, samples: &[f32], st: &mut Stages) -> String {
    let t = Instant::now();
    let raw = e.stt.transcribe(samples).unwrap_or_default();
    st.stt = ms(t);
    if raw.trim().is_empty() {
        return String::new();
    }
    let t = Instant::now();
    let tail = &samples[samples.len().saturating_sub(16_000 * 30)..];
    let _emb = e.spk.embed(tail);
    st.speaker = ms(t);
    let cmd = text::apply_voice_commands(&raw, &[]);
    let (mut working, _) = text::correct_vocabulary(&cmd.text, &[], &HashMap::new());
    let style = Style::Casual;
    let t = Instant::now();
    let req = llm::Request { text: &working, style, app: "Notepad", vocab: &[], fixes: &[] };
    if let Ok(c) = e.llm.cleanup(&req) {
        working = c;
    }
    working = text::strip_fillers(&working);
    st.llm = ms(t);
    let t = Instant::now();
    working = text::grammar_check(&working, style).text;
    st.punct = ms(t);
    working = text::restore_caps(&working, &cmd.caps);
    working.trim_matches(' ').to_string()
}

/// v0.1.6's launch warm-up (lib.rs `warm`): STT, then speaker, then the LLM, in series.
fn legacy_warm(e: &Eng) -> std::thread::JoinHandle<Value> {
    let (stt, spk, llm) = (e.stt.clone(), e.spk.clone(), e.llm.clone());
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let _ = stt.ensure_loaded();
        let a = ms(t0);
        let _ = spk.ensure_loaded();
        let b = ms(t0);
        let _ = llm.warm_up();
        let c = ms(t0);
        json!({ "stt_ready_ms": round1(a), "speaker_ready_ms": round1(b), "llm_ready_ms": round1(c) })
    })
}

// ------------------------------------------------------------------ takes

fn upsample(x: &[f32]) -> Vec<f32> {
    let r = sherpa_onnx::LinearResampler::create(16_000, MIC_RATE as i32).unwrap();
    r.resample(x, true)
}

/// Low-level noise like a quiet room through a laptop mic (about -66 dBFS), deterministic.
fn room_noise(n: usize, seed: u64) -> Vec<f32> {
    let mut s = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (0..n)
        .map(|_| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((s >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.001
        })
        .collect()
}

struct TakeOut {
    release_ms: f64,
    text: String,
    stages: Stages,
}

/// Play `clip` (+ `quiet` seconds of held quiet) into a live buffer in real
/// time, with the app's live-partials loop running, then "release" and run
/// the release path. Returns release -> text.
fn take_legacy(e: &Eng, clip: &[f32], quiet: f32, seed: u64) -> TakeOut {
    let mut a = clip.to_vec();
    a.extend(room_noise((quiet * 16_000.0) as usize, seed));
    let native = upsample(&a);
    let live = audio::Live { buf: Arc::new(Mutex::new(Vec::new())), rate: MIC_RATE };
    let stop = Arc::new(AtomicBool::new(false));
    // Live partials, as pipeline.rs `start` runs them.
    {
        let live = live.clone();
        let stop = stop.clone();
        let stt = e.stt.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            while !stop.load(Ordering::SeqCst) {
                if stt.is_loaded() {
                    let snap = live.snapshot_16k(12.0);
                    let _ = stt.try_transcribe(&snap);
                }
                std::thread::sleep(Duration::from_millis(650));
            }
        });
    }
    feed(&live, &native);
    let release = Instant::now();
    stop.store(true, Ordering::SeqCst);
    let samples = std::mem::take(&mut *live.buf.lock().unwrap());
    let mut st = Stages::default();
    let t = Instant::now();
    let s16 = audio::resample(&samples, MIC_RATE);
    st.resample = ms(t);
    let text = legacy_core(e, &s16, &mut st);
    TakeOut { release_ms: ms(release), text, stages: st }
}

/// Real-time feed in 10 ms blocks (what a mic callback delivers).
fn feed(live: &audio::Live, native: &[f32]) {
    let block = (MIC_RATE / 100) as usize;
    let start = Instant::now();
    for (i, ch) in native.chunks(block).enumerate() {
        let due = start + Duration::from_millis(10 * (i as u64 + 1));
        let now = Instant::now();
        if due > now {
            std::thread::sleep(due - now);
        }
        live.buf.lock().unwrap().extend_from_slice(ch);
    }
}

// ------------------------------------------------------------------ main

fn main() {
    if std::env::args().nth(1).as_deref() == Some("mic") {
        // Separate process: a machine with no audio device can crash in the driver.
        let out = std::env::args().nth(2).unwrap_or("mic.json".into());
        let v = mic_probe();
        eprintln!("[bench] mic {v}");
        std::fs::write(out, serde_json::to_string_pretty(&v).unwrap()).unwrap();
        return;
    }
    let a = args();
    let clips = load_clips(&a.bench);
    let cleanup_set = load_cleanup(&a.bench);
    let parakeet = a.models.join("parakeet-tdt-0.6b-v2-int8");
    let spk_path = a.models.join("3dspeaker_speech_eres2net_sv_en_voxceleb_16k.onnx");
    let e = Eng { stt: Arc::new(stt::Stt::new(&parakeet)), spk: Arc::new(speaker::SpeakerId::new(&spk_path)), llm: Arc::new(llm::Llm::new(a.llm.clone())) };
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0);
    eprintln!("[bench] {} clips, {} cleanup texts, {} logical CPUs, llm {}", clips.len(), cleanup_set.len(), cores, a.llm.display());
    let mut out = json!({ "label": a.label, "os": std::env::consts::OS, "logical_cpus": cores, "llm": a.llm.file_name().map(|f| f.to_string_lossy().to_string()), "mode": "legacy-v0.1.6" });

    // 1. First press right after launch: warm-up starts, the user is already talking.
    let t_launch = Instant::now();
    let warm = legacy_warm(&e);
    let first = take_legacy(&e, &clips[0].audio, 0.6, 1);
    let first_total = ms(t_launch);
    let warm_v = warm.join().unwrap();
    eprintln!("[bench] first press after launch: release->text {:.0} ms ({:?})", first.release_ms, first.text);
    out["first_press"] = json!({ "release_to_text_ms": round1(first.release_ms), "launch_to_text_ms": round1(first_total), "clip_secs": clips[0].audio.len() as f64 / 16000.0, "load": warm_v });

    // 2. Batch: every clip through the release path (no real-time play), stage times + WER.
    let mut errs = 0;
    let mut nref = 0;
    let mut st_all: Vec<Stages> = vec![];
    let mut core_ms: Vec<f64> = vec![];
    let mut per_clip = vec![];
    for c in &clips {
        let mut st = Stages::default();
        let t = Instant::now();
        let hyp = legacy_core(&e, &c.audio, &mut st);
        core_ms.push(ms(t));
        let (er, n) = word_errors(&c.refr, &hyp);
        errs += er;
        nref += n;
        per_clip.push(json!({ "id": c.id, "hyp": hyp, "errors": er, "words": n }));
        st_all.push(st);
    }
    let wer = 100.0 * errs as f64 / nref.max(1) as f64;
    eprintln!("[bench] WER {wer:.2}% ({errs}/{nref})");
    let col = |f: fn(&Stages) -> f64| -> Vec<f64> { st_all.iter().map(f).collect() };
    out["accuracy"] = json!({ "wer_percent": (wer * 100.0).round() / 100.0, "errors": errs, "ref_words": nref, "clips": per_clip });
    out["stages_batch"] = json!({
        "stt": summary(&col(|s| s.stt)), "speaker": summary(&col(|s| s.speaker)), "llm": summary(&col(|s| s.llm)), "punct": summary(&col(|s| s.punct)), "core_total": summary(&core_ms)
    });

    // 3. Real-time takes: pause before release (1.0 s held quiet) and no pause.
    let n = a.takes.min(clips.len());
    let mut pause = vec![];
    let mut nopause = vec![];
    let mut stg = vec![];
    for (i, c) in clips.iter().take(n).enumerate() {
        let p = take_legacy(&e, &c.audio, 1.0, 100 + i as u64);
        let q = take_legacy(&e, &c.audio, 0.0, 200 + i as u64);
        eprintln!("[bench] take {} pause {:.0} ms / no pause {:.0} ms", c.id, p.release_ms, q.release_ms);
        pause.push(p.release_ms);
        nopause.push(q.release_ms);
        stg.push(p.stages);
        stg.push(q.stages);
    }
    let colt = |f: fn(&Stages) -> f64| -> Vec<f64> { stg.iter().map(f).collect() };
    out["takes"] = json!({
        "pause_1s_release_to_text": summary(&pause),
        "no_pause_release_to_text": summary(&nopause),
        "stages": { "resample": summary(&colt(|s| s.resample)), "stt": summary(&colt(|s| s.stt)), "speaker": summary(&colt(|s| s.speaker)), "llm": summary(&colt(|s| s.llm)), "punct": summary(&colt(|s| s.punct)) }
    });

    // 4. Press after idle.
    std::thread::sleep(Duration::from_secs(a.idle_secs));
    let idle = take_legacy(&e, &clips[1].audio, 0.6, 7);
    let again = take_legacy(&e, &clips[1].audio, 0.6, 8);
    eprintln!("[bench] after {} s idle: {:.0} ms, right after: {:.0} ms", a.idle_secs, idle.release_ms, again.release_ms);
    out["after_idle"] = json!({ "idle_secs": a.idle_secs, "release_to_text_ms": round1(idle.release_ms), "next_press_ms": round1(again.release_ms), "stt_ms": round1(idle.stages.stt), "llm_ms": round1(idle.stages.llm) });

    // 5. Cleanup stage on dictation-style text, per model size.
    let mut models = vec![(a.llm.clone(), e.llm.clone())];
    if let Some(p) = &a.llm_alt {
        models.push((p.clone(), Arc::new(llm::Llm::new(p.clone()))));
    }
    let mut cl = serde_json::Map::new();
    for (p, m) in &models {
        let _ = m.warm_up();
        let mut times = vec![];
        let mut e_sum = 0;
        let mut n_sum = 0;
        let mut outs = vec![];
        for (inp, want) in &cleanup_set {
            let t = Instant::now();
            let req = llm::Request { text: inp, style: Style::Casual, app: "Notepad", vocab: &[], fixes: &[] };
            let mut w = m.cleanup(&req).unwrap_or_else(|_| inp.clone());
            w = text::strip_fillers(&w);
            w = text::grammar_check(&w, Style::Casual).text;
            times.push(ms(t));
            let (er, nn) = word_errors(want, &w);
            e_sum += er;
            n_sum += nn;
            outs.push(json!({ "in": inp, "out": w, "errors": er }));
        }
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        eprintln!("[bench] cleanup {name}: p50 {:.0} ms, cleanup WER {:.1}%", pct(&times, 50.0), 100.0 * e_sum as f64 / n_sum as f64);
        cl.insert(name, json!({ "ms": summary(&times), "cleanup_wer_percent": round1(100.0 * e_sum as f64 / n_sum.max(1) as f64), "outputs": outs }));
    }
    out["cleanup_text"] = Value::Object(cl);

    std::fs::write(&a.out, serde_json::to_string_pretty(&out).unwrap()).unwrap();
    eprintln!("[bench] wrote {}", a.out.display());
    std::process::exit(0); // skip model teardown
}

fn mic_probe() -> Value {
    let mut start = vec![];
    let mut first = vec![];
    let mut err = None;
    for _ in 0..10 {
        let t = Instant::now();
        match audio::Recorder::start(None) {
            Ok(r) => {
                start.push(ms(t));
                let t2 = Instant::now();
                while r.live.buf.lock().unwrap().is_empty() && t2.elapsed() < Duration::from_secs(2) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                first.push(ms(t));
                let _ = r.stop();
            }
            Err(e) => {
                err = Some(e);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    json!({ "device": audio::default_device(), "error": err, "press_to_capture_started_ms": summary(&start), "press_to_first_audio_ms": summary(&first) })
}
