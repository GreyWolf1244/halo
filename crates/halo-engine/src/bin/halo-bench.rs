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
//! Every measurement is a same-run A/B: "legacy" is v0.1.6's release path
//! (kept behind switches: logical-core threads, one-token LLM decoding,
//! speaker after STT, whole take, LLM always, serial model loading, no mic
//! linger) and "new" is v0.1.7's (Tachys, canonical quiet tail, LLM gate,
//! prompt-lookup decoding, physical-core threads, speaker beside STT,
//! parallel load + warm-up, re-warm after idle, mic linger + pre-roll).
//!
//! Usage:
//!   halo-bench --models DIR --llm FILE [--llm-alt FILE] --bench DIR --out FILE [--label L] [--baseline FILE]
//!   halo-bench cold --mode legacy|new --models DIR --llm FILE --bench DIR --out FILE   (fresh process: first press after launch)

use halo_core::text::{self, Style};
use halo_engine::{audio, core, llm, speaker, stt, tachys, vad};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MIC_RATE: u32 = 48_000;

/// Run the LLM on every take (to time Tachys with the LLM in the pass; LibriSpeech is clean read speech, so the gate skips it).
static FORCE_LLM: AtomicBool = AtomicBool::new(false);

fn wants_llm(t: &str) -> bool {
    FORCE_LLM.load(Ordering::SeqCst) || text::needs_llm(t, Style::Casual)
}

struct Args {
    models: PathBuf,
    llm: PathBuf,
    llm_alt: Option<PathBuf>,
    bench: PathBuf,
    out: PathBuf,
    label: String,
    takes: usize,
    idle_secs: u64,
    cold: bool,
    mode: String,
    baseline: Option<PathBuf>,
}

fn args() -> Args {
    let mut a = Args { models: "models".into(), llm: PathBuf::new(), llm_alt: None, bench: "bench".into(), out: "bench-out.json".into(), label: "run".into(), takes: 12, idle_secs: 30, cold: false, mode: "new".into(), baseline: None };
    let v: Vec<String> = std::env::args().collect();
    let mut i = 1;
    if v.get(1).map(|x| x == "cold").unwrap_or(false) {
        a.cold = true;
        i = 2;
    }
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
            "--mode" => a.mode = next,
            "--baseline" => a.baseline = Some(next.into()),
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

#[derive(Default, Clone, Debug)]
struct Stages {
    vad: f64,
    stt: f64,
    speaker: f64,
    llm: f64,
    punct: f64,
    resample: f64,
    llm_ran: bool,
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
    st.llm_ran = true;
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
    audio_env(false);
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


fn audio_env(new: bool) {
    std::env::set_var("HALO_MIC_LINGER", if new { "1" } else { "0" });
}

// ------------------------------------------------------------------ v0.1.7 path

fn vad_model() -> PathBuf {
    let dir = std::env::temp_dir().join("halo-bench");
    vad::model_path(&dir).expect("vad model")
}

/// v0.1.7's release path after the canonical input is built: speech and
/// speaker side by side (or the speculative pass's result), the LLM only when
/// the gate says so, then the rule passes.
fn new_core(e: &Eng, samples: &[f32], heard: Option<core::Heard>, st: &mut Stages) -> String {
    let h = match heard {
        Some(h) => h,
        None => core::hear(&e.stt, Some(&e.spk), samples, true).unwrap_or_default(),
    };
    st.stt = h.stt_ms;
    st.speaker = h.speaker_ms;
    if h.raw.trim().is_empty() {
        return String::new();
    }
    let cmd = text::apply_voice_commands(&h.raw, &[]);
    let (mut working, _) = text::correct_vocabulary(&cmd.text, &[], &HashMap::new());
    let style = Style::Casual;
    let t = Instant::now();
    if wants_llm(&working) {
        let req = llm::Request { text: &working, style, app: "Notepad", vocab: &[], fixes: &[] };
        if let Ok(c) = e.llm.cleanup(&req) {
            working = c;
        }
        st.llm_ran = true;
    }
    working = text::strip_fillers(&working);
    st.llm = ms(t);
    let t = Instant::now();
    working = text::grammar_check(&working, style).text;
    st.punct = ms(t);
    working = text::restore_caps(&working, &cmd.caps);
    working.trim_matches(' ').to_string()
}

/// What the speculative pass runs (the app's runner does the same with its
/// dictionary and speaker profiles).
fn spec_runner(e: &Eng) -> tachys::Runner<core::Heard> {
    let (stt, spk, llm) = (e.stt.clone(), e.spk.clone(), e.llm.clone());
    Arc::new(move |input: &[f32], cancel: &AtomicBool| {
        let h = core::hear(&stt, Some(&spk), input, true).ok()?;
        if cancel.load(Ordering::SeqCst) || h.raw.trim().is_empty() {
            return Some(h);
        }
        let cmd = text::apply_voice_commands(&h.raw, &[]);
        let (working, _) = text::correct_vocabulary(&cmd.text, &[], &HashMap::new());
        if wants_llm(&working) {
            let req = llm::Request { text: &working, style: Style::Casual, app: "Notepad", vocab: &[], fixes: &[] };
            llm.cleanup_with(&req, cancel).ok()?;
        }
        Some(h)
    })
}

/// v0.1.7's launch warm-up: the three models load side by side, the speech
/// model gets a warm-up decode, the LLM evaluates its fixed prompt.
fn new_warm(e: &Eng) -> std::thread::JoinHandle<Value> {
    let (stt, spk, llm) = (e.stt.clone(), e.spk.clone(), e.llm.clone());
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let a = std::thread::spawn(move || {
            let _ = stt.warm();
            ms(t0)
        });
        let b = std::thread::spawn(move || {
            let _ = spk.ensure_loaded();
            ms(t0)
        });
        let c = std::thread::spawn(move || {
            let _ = llm.warm_up();
            ms(t0)
        });
        json!({ "stt_ready_ms": round1(a.join().unwrap()), "speaker_ready_ms": round1(b.join().unwrap()), "llm_ready_ms": round1(c.join().unwrap()) })
    })
}

struct NewTake {
    out: TakeOut,
    outcome: tachys::Outcome,
}

fn take_new(e: &Eng, vadm: &Path, clip: &[f32], quiet: f32, seed: u64, speculate: bool, rewarm: bool) -> NewTake {
    audio_env(true);
    e.llm.clear_memo(); // each take starts cold, like a new sentence would
    let mut a = clip.to_vec();
    a.extend(room_noise((quiet * 16_000.0) as usize, seed));
    let native = upsample(&a);
    let live = audio::Live { buf: Arc::new(Mutex::new(Vec::new())), rate: MIC_RATE };
    if rewarm {
        // Press after a long idle: re-warm in the background while they talk.
        let (stt, llm) = (e.stt.clone(), e.llm.clone());
        std::thread::spawn(move || {
            let _ = stt.warm();
            llm.rewarm();
        });
    }
    let tach = tachys::Tachys::new(live.clone(), Some(vadm), spec_runner(e), speculate);
    tach.watch();
    let stop = Arc::new(AtomicBool::new(false));
    {
        let live = live.clone();
        let stop = stop.clone();
        let stt = e.stt.clone();
        let tach = tach.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            let mut seen = 0;
            while !stop.load(Ordering::SeqCst) {
                let ep = tach.voice_epoch();
                if stt.is_loaded() && !tach.busy() && ep != seen {
                    seen = ep;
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
    let (input, heard, outcome) = tach.finish(&samples);
    let mut st = Stages { vad: outcome.vad_ms, ..Default::default() };
    let text = new_core(e, &input, heard, &mut st);
    NewTake { out: TakeOut { release_ms: ms(release), text, stages: st }, outcome }
}

fn make_eng(a: &Args, legacy: bool) -> Eng {
    let parakeet = a.models.join("parakeet-tdt-0.6b-v2-int8");
    let spk_path = a.models.join("3dspeaker_speech_eres2net_sv_en_voxceleb_16k.onnx");
    let e = Eng { stt: Arc::new(stt::Stt::new(&parakeet)), spk: Arc::new(speaker::SpeakerId::new(&spk_path)), llm: Arc::new(llm::Llm::new(a.llm.clone())) };
    if legacy {
        e.stt.set_threads(stt::legacy_threads());
        e.llm.set_opts(llm::Opts::legacy());
    }
    e
}

fn stage_summary(v: &[Stages]) -> Value {
    let col = |f: fn(&Stages) -> f64| -> Vec<f64> { v.iter().map(f).collect() };
    json!({
        "vad": summary(&col(|s| s.vad)), "resample": summary(&col(|s| s.resample)), "stt": summary(&col(|s| s.stt)), "speaker": summary(&col(|s| s.speaker)),
        "llm": summary(&col(|s| s.llm)), "punct": summary(&col(|s| s.punct)), "llm_ran": v.iter().filter(|s| s.llm_ran).count(), "n": v.len()
    })
}

// ------------------------------------------------------------------ main

fn cold_main(a: &Args) {
    // A fresh process: first press right after launch, models loading while the user talks.
    let clips = load_clips(&a.bench);
    let legacy = a.mode == "legacy";
    let e = make_eng(a, legacy);
    let vadm = vad_model();
    let t_launch = Instant::now();
    let (warm, r) = if legacy {
        let w = legacy_warm(&e);
        (w, take_legacy(&e, &clips[0].audio, 0.6, 1))
    } else {
        let w = new_warm(&e);
        (w, take_new(&e, &vadm, &clips[0].audio, 0.6, 1, true, false).out)
    };
    let total = ms(t_launch);
    let load = warm.join().unwrap();
    eprintln!("[bench] cold {}: first press release->text {:.0} ms, launch->text {:.0} ms, load {}", a.mode, r.release_ms, total, load);
    let out = json!({ "mode": a.mode, "release_to_text_ms": round1(r.release_ms), "launch_to_text_ms": round1(total), "text": r.text, "load": load, "stages": format!("{:?}", r.stages) });
    std::fs::write(&a.out, serde_json::to_string_pretty(&out).unwrap()).unwrap();
    std::process::exit(0);
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("mic") {
        // Separate process: a machine with no audio device can crash in the driver.
        let out = std::env::args().nth(2).unwrap_or("mic.json".into());
        let v = json!({ "legacy": mic_probe(false), "new": mic_probe(true) });
        eprintln!("[bench] mic {v}");
        std::fs::write(out, serde_json::to_string_pretty(&v).unwrap()).unwrap();
        std::process::exit(0);
    }
    if std::env::args().nth(1).as_deref() == Some("llm") {
        return llm_main();
    }
    let a = args();
    if a.cold {
        return cold_main(&a);
    }
    let clips = load_clips(&a.bench);
    let cleanup_set = load_cleanup(&a.bench);
    let vadm = vad_model();
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0);
    eprintln!("[bench] {} clips, {} cleanup texts, {} logical / {} physical CPUs, llm {}", clips.len(), cleanup_set.len(), cores, halo_engine::physical_cores(), a.llm.display());
    let old = make_eng(&a, true);
    let new = make_eng(&a, false);
    for (name, e) in [("legacy", &old), ("new", &new)] {
        let _ = e.stt.ensure_loaded();
        let _ = e.spk.ensure_loaded();
        let _ = e.llm.warm_up();
        eprintln!("[bench] {name}: stt threads {}, llm {:?}", e.stt.threads(), e.llm.opts());
    }
    let mut out = json!({
        "label": a.label, "os": std::env::consts::OS, "logical_cpus": cores, "physical_cpus": halo_engine::physical_cores(),
        "llm": a.llm.file_name().map(|f| f.to_string_lossy().to_string()),
        "threads": { "legacy": { "stt": old.stt.threads(), "llm": old.llm.opts().threads }, "new": { "stt": new.stt.threads(), "llm": new.llm.opts().threads } }
    });
    let mut fail: Vec<String> = vec![];

    // 1. Batch: every clip through both release paths (no real-time play), alternating which goes first.
    let mut acc = serde_json::Map::new();
    let mut stages = serde_json::Map::new();
    let mut res: HashMap<&str, (usize, usize, Vec<Stages>, Vec<f64>, Vec<Value>)> = HashMap::new();
    for (i, c) in clips.iter().enumerate() {
        let order: [&str; 2] = if i % 2 == 0 { ["legacy", "new"] } else { ["new", "legacy"] };
        for m in order {
            let mut st = Stages::default();
            let t = Instant::now();
            let hyp = if m == "legacy" {
                legacy_core(&old, &c.audio, &mut st)
            } else {
                // Same canonical input the release builds (VAD-trimmed tail).
                let tv = Instant::now();
                let mut tr = vad::VadTracker::new(&vadm, 16_000).unwrap();
                tr.push(&c.audio);
                let input = vad::canonical_input(&c.audio, 16_000, tr.cut_native().filter(|x| *x < c.audio.len()));
                st.vad = ms(tv);
                new_core(&new, &input, None, &mut st)
            };
            let total = ms(t);
            let (er, n) = word_errors(&c.refr, &hyp);
            let r = res.entry(m).or_default();
            r.0 += er;
            r.1 += n;
            r.2.push(st);
            r.3.push(total);
            r.4.push(json!({ "id": c.id, "hyp": hyp, "errors": er }));
        }
    }
    for m in ["legacy", "new"] {
        let (er, n, st, tot, per) = res.remove(m).unwrap();
        let wer = 100.0 * er as f64 / n.max(1) as f64;
        eprintln!("[bench] {m}: WER {wer:.2}% ({er}/{n}), core p50 {:.0} ms", pct(&tot, 50.0));
        acc.insert(m.into(), json!({ "wer_percent": (wer * 100.0).round() / 100.0, "errors": er, "ref_words": n, "clips": per }));
        let mut s = stage_summary(&st);
        s["core_total"] = summary(&tot);
        stages.insert(m.into(), s);
    }
    out["accuracy"] = Value::Object(acc);
    out["stages_batch"] = Value::Object(stages);

    // Accuracy guard: v0.1.7 WER within 0.5 points of the v0.1.6 baseline.
    let new_wer = out["accuracy"]["new"]["wer_percent"].as_f64().unwrap_or(100.0);
    let legacy_wer = out["accuracy"]["legacy"]["wer_percent"].as_f64().unwrap_or(100.0);
    let base_wer = a.baseline.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v["wer_percent"][std::env::consts::OS].as_f64().or(v["wer_percent"]["any"].as_f64()));
    let reference = base_wer.unwrap_or(legacy_wer);
    let guard_ok = new_wer <= reference + 0.5;
    out["accuracy_guard"] = json!({ "baseline_wer": base_wer, "legacy_same_run_wer": legacy_wer, "new_wer": new_wer, "limit": reference + 0.5, "pass": guard_ok });
    if !guard_ok {
        fail.push(format!("accuracy guard: WER {new_wer:.2}% > {:.2}% + 0.5", reference));
    }

    // 2. Real-time takes: pause before release (1.0 s held quiet) and no pause.
    let n = a.takes.min(clips.len());
    let mut t_legacy = (vec![], vec![], vec![]);
    let mut t_on = (vec![], vec![], vec![]);
    let mut t_off = (vec![], vec![], vec![]);
    let mut mismatches = vec![];
    let mut hits = (0, 0);
    for (i, c) in clips.iter().take(n).enumerate() {
        for (quiet, label) in [(1.0f32, "pause"), (0.0, "nopause")] {
            let seed = 100 + i as u64 * 10 + (quiet as u64);
            let l = take_legacy(&old, &c.audio, quiet, seed);
            let on = take_new(&new, &vadm, &c.audio, quiet, seed, true, false);
            let off = take_new(&new, &vadm, &c.audio, quiet, seed, false, false);
            eprintln!("[bench] take {} {label}: legacy {:.0} ms | tachys on {:.0} ms (hit {}, waited {:.0}) | off {:.0} ms", c.id, l.release_ms, on.out.release_ms, on.outcome.hit, on.outcome.waited_ms, off.out.release_ms);
            if on.out.text != off.out.text {
                mismatches.push(json!({ "id": c.id, "case": label, "on": on.out.text, "off": off.out.text }));
            }
            if quiet > 0.0 {
                hits.1 += 1;
                if on.outcome.hit {
                    hits.0 += 1;
                }
            }
            let (lv, onv, offv) = if quiet > 0.0 { (&mut t_legacy.0, &mut t_on.0, &mut t_off.0) } else { (&mut t_legacy.1, &mut t_on.1, &mut t_off.1) };
            lv.push(l.release_ms);
            onv.push(on.out.release_ms);
            offv.push(off.out.release_ms);
            t_legacy.2.push(l.stages);
            t_on.2.push(on.out.stages);
            t_off.2.push(off.out.stages);
        }
    }
    if !mismatches.is_empty() {
        fail.push(format!("Tachys on vs off gave different text in {} takes", mismatches.len()));
    }
    out["takes"] = json!({
        "n": n,
        "legacy": { "pause_1s": summary(&t_legacy.0), "no_pause": summary(&t_legacy.1), "stages": stage_summary(&t_legacy.2) },
        "new_tachys_on": { "pause_1s": summary(&t_on.0), "no_pause": summary(&t_on.1), "stages": stage_summary(&t_on.2) },
        "new_tachys_off": { "pause_1s": summary(&t_off.0), "no_pause": summary(&t_off.1), "stages": stage_summary(&t_off.2) },
        "tachys_hits_on_pause": format!("{}/{}", hits.0, hits.1),
        "tachys_on_off_identical": mismatches.is_empty(),
        "mismatches": mismatches,
    });

    // 2b. Same takes with the LLM forced on (what disfluent speech costs): Tachys on vs off.
    FORCE_LLM.store(true, Ordering::SeqCst);
    let nf = n.min(6);
    let (mut f_on, mut f_off, mut f_on_np, mut f_stages) = (vec![], vec![], vec![], vec![]);
    let mut f_mism = 0;
    for (i, c) in clips.iter().take(nf).enumerate() {
        let seed = 500 + i as u64;
        let on = take_new(&new, &vadm, &c.audio, 1.0, seed, true, false);
        let off = take_new(&new, &vadm, &c.audio, 1.0, seed, false, false);
        let np = take_new(&new, &vadm, &c.audio, 0.0, seed, true, false);
        eprintln!("[bench] take {} LLM forced: pause tachys on {:.0} ms (hit {}) / off {:.0} ms / no pause {:.0} ms", c.id, on.out.release_ms, on.outcome.hit, off.out.release_ms, np.out.release_ms);
        if on.out.text != off.out.text {
            f_mism += 1;
        }
        f_on.push(on.out.release_ms);
        f_off.push(off.out.release_ms);
        f_on_np.push(np.out.release_ms);
        f_stages.push(off.out.stages);
    }
    FORCE_LLM.store(false, Ordering::SeqCst);
    if f_mism > 0 {
        fail.push(format!("Tachys on vs off (LLM forced) gave different text in {f_mism} takes"));
    }
    out["takes_llm_forced"] = json!({ "n": nf, "pause_1s_tachys_on": summary(&f_on), "pause_1s_tachys_off": summary(&f_off), "no_pause_tachys_on": summary(&f_on_np), "stages_off": stage_summary(&f_stages), "on_off_identical": f_mism == 0 });

    // 3. Press after idle (each path idles on its own).
    let mut idle = serde_json::Map::new();
    for m in ["legacy", "new"] {
        std::thread::sleep(Duration::from_secs(a.idle_secs));
        let (r1, r2) = if m == "legacy" {
            (take_legacy(&old, &clips[1].audio, 0.0, 7), take_legacy(&old, &clips[1].audio, 0.0, 8))
        } else {
            (take_new(&new, &vadm, &clips[1].audio, 0.0, 7, true, true).out, take_new(&new, &vadm, &clips[1].audio, 0.0, 8, true, false).out)
        };
        eprintln!("[bench] {m} after {} s idle (no pause): {:.0} ms, right after: {:.0} ms", a.idle_secs, r1.release_ms, r2.release_ms);
        idle.insert(m.into(), json!({ "release_to_text_ms": round1(r1.release_ms), "next_press_ms": round1(r2.release_ms), "stt_ms": round1(r1.stages.stt), "llm_ms": round1(r1.stages.llm) }));
    }
    out["after_idle"] = json!({ "idle_secs": a.idle_secs, "legacy": idle["legacy"], "new": idle["new"] });

    // 4. Cleanup stage on dictation-style text: legacy decoding vs prompt-lookup, gate off vs on, per model size.
    let mut models = vec![(a.llm.clone(), None)];
    if let Some(p) = &a.llm_alt {
        models.push((p.clone(), Some(Arc::new(llm::Llm::new(p.clone())))));
    }
    let mut cl = serde_json::Map::new();
    for (p, alt) in &models {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let (m_old, m_new) = match alt {
            None => (old.llm.clone(), new.llm.clone()),
            Some(m) => (m.clone(), m.clone()),
        };
        let mut per = serde_json::Map::new();
        let mut agree = 0;
        let mut plain_outs: Vec<String> = vec![];
        for variant in ["legacy", "new", "new+gate"] {
            let m = if variant == "legacy" { &m_old } else { &m_new };
            if alt.is_some() {
                m.set_opts(if variant == "legacy" { llm::Opts::legacy() } else { llm::Opts { memo: false, ..llm::Opts::default() } });
            } else if variant != "legacy" {
                m.set_opts(llm::Opts { memo: false, ..llm::Opts::default() });
            }
            let _ = m.warm_up();
            let mut times = vec![];
            let (mut e_sum, mut n_sum, mut ran) = (0, 0, 0);
            let mut outs = vec![];
            for (k, (inp, want)) in cleanup_set.iter().enumerate() {
                let t = Instant::now();
                let gate = variant != "new+gate" || text::needs_llm(inp, Style::Casual);
                let mut w = inp.clone();
                if gate {
                    ran += 1;
                    let req = llm::Request { text: inp, style: Style::Casual, app: "Notepad", vocab: &[], fixes: &[] };
                    w = m.cleanup(&req).unwrap_or_else(|_| inp.clone());
                }
                if variant == "legacy" {
                    plain_outs.push(w.clone());
                } else if variant == "new" && plain_outs.get(k) == Some(&w) {
                    agree += 1;
                }
                w = text::strip_fillers(&w);
                w = text::grammar_check(&w, Style::Casual).text;
                times.push(ms(t));
                let (er, nn) = word_errors(want, &w);
                e_sum += er;
                n_sum += nn;
                outs.push(json!({ "in": inp, "out": w, "errors": er, "llm": gate }));
            }
            eprintln!("[bench] cleanup {name} {variant}: p50 {:.0} p95 {:.0} ms, cleanup WER {:.1}%, LLM ran {ran}/{}", pct(&times, 50.0), pct(&times, 95.0), 100.0 * e_sum as f64 / n_sum as f64, cleanup_set.len());
            per.insert(variant.into(), json!({ "ms": summary(&times), "cleanup_wer_percent": round1(100.0 * e_sum as f64 / n_sum.max(1) as f64), "llm_ran": ran, "outputs": outs }));
        }
        per.insert("new_same_output_as_legacy".into(), json!(format!("{agree}/{}", cleanup_set.len())));
        cl.insert(name, Value::Object(per));
    }
    new.llm.set_opts(llm::Opts::default());
    out["cleanup_text"] = Value::Object(cl);

    out["fail"] = json!(fail);
    std::fs::write(&a.out, serde_json::to_string_pretty(&out).unwrap()).unwrap();
    eprintln!("[bench] wrote {}", a.out.display());
    if !fail.is_empty() {
        eprintln!("[bench] FAIL: {}", fail.join("; "));
        std::process::exit(1);
    }
    std::process::exit(0); // skip model teardown
}

fn mic_probe(new: bool) -> Value {
    audio_env(new);
    audio::close_idle();
    std::thread::sleep(Duration::from_millis(300));
    let mut start = vec![];
    let mut first = vec![];
    let mut reused = 0;
    let mut err = None;
    for _ in 0..10 {
        let t = Instant::now();
        match audio::Recorder::start(None) {
            Ok(r) => {
                start.push(ms(t));
                if r.reused {
                    reused += 1;
                }
                let have = r.pre_roll;
                let t2 = Instant::now();
                while r.live.buf.lock().unwrap().len() <= have && t2.elapsed() < Duration::from_secs(2) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                first.push(ms(t));
                std::thread::sleep(Duration::from_millis(400));
                let _ = r.stop();
            }
            Err(e) => {
                err = Some(e);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    audio::close_idle();
    json!({ "device": audio::default_device(), "error": err, "presses_reusing_open_stream": reused, "press_to_capture_started_ms": summary(&start), "press_to_first_new_audio_ms": summary(&first) })
}

/// halo-bench llm FILE BENCH_DIR: cleanup-stage grid (threads x draft length) with draft acceptance.
fn llm_main() {
    let v: Vec<String> = std::env::args().collect();
    let path = PathBuf::from(&v[2]);
    let set = load_cleanup(Path::new(&v[3]));
    let m = llm::Llm::new(path);
    let logical = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) as i32;
    let physical = halo_engine::physical_cores() as i32;
    let mut base: Vec<String> = vec![];
    for threads in [logical.min(8), physical.clamp(2, 8)] {
        for k in [0usize, 4, 10] {
            m.set_opts(llm::Opts { threads, lookahead: k, memo: false });
            let _ = m.warm_up();
            let _ = m.take_stats();
            let mut times = vec![];
            let mut same = 0;
            for (i, (inp, _)) in set.iter().enumerate() {
                let t = Instant::now();
                let req = llm::Request { text: inp, style: Style::Casual, app: "Notepad", vocab: &[], fixes: &[] };
                let o = m.cleanup(&req).unwrap_or_default();
                times.push(ms(t));
                if base.len() < set.len() {
                    base.push(o.clone());
                }
                if base[i] == o {
                    same += 1;
                }
            }
            let (steps, drafted, acc) = m.take_stats();
            eprintln!("[bench] llm threads {threads} lookahead {k}: p50 {:.0} p95 {:.0} ms, decode steps {steps}, drafted {drafted}, accepted {acc}, same as first {same}/{}", pct(&times, 50.0), pct(&times, 95.0), set.len());
        }
    }
    std::process::exit(0);
}
