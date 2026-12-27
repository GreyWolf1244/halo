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
//! Every measurement is a same-run A/B: "legacy" is v0.1.8's release path as
//! released (0.3 s pads, LLM on physical cores, no draft, wide token cap,
//! speaker ID beside STT, 12 s live preview every 650 ms) and "new" is
//! v0.1.9's (hardware tier -> Speed / Balanced / Quality, 1 s LLM budget in
//! Balanced, 0.1 s pads, LLM on all logical CPUs, draft 4 for big models,
//! tight token cap, no speaker ID at release on 2-core machines, lighter
//! preview on weak ones).
//!
//! Weak-machine runs: HALO_CORES=2 under `taskset -c 0,1` (Linux CI).
//! HALO_SPEED=speed|balanced|quality overrides the automatic choice.
//!
//! Usage:
//!   halo-bench --models DIR --llm FILE [--llm-alt FILE] --bench DIR --out FILE [--label L] [--baseline FILE] [--takes N] [--forced N] [--idle SECS (0 = skip)]
//!   halo-bench cold --mode legacy|new --models DIR --llm FILE --bench DIR --out FILE   (fresh process: first press after launch)

use halo_core::text::{self, Style};
use halo_core::focus::Sensitivity;
use halo_engine::focus::{FocusCfg, Pending};
use halo_engine::{audio, core, focus, hw, llm, speaker, stt, tachys, vad};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[path = "../bench_insert.rs"]
mod bench_insert;
#[path = "../bench_e2e.rs"]
mod e2e;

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
    forced: usize,
    /// Engine the A/B compares against: "v017" (v0.1.8 as released) or "v019".
    legacy: String,
    mix: bool,
    mix_dir: PathBuf,
    realtime: usize,
    e2e: bool,
    speakers: usize,
    offcheck: usize,
    insert: String,
}

fn args() -> Args {
    let mut a = Args { models: "models".into(), llm: PathBuf::new(), llm_alt: None, bench: "bench".into(), out: "bench-out.json".into(), label: "run".into(), takes: 12, idle_secs: 30, cold: false, mode: "new".into(), baseline: None, forced: 6, legacy: "v017".into(), mix: false, mix_dir: "bench/mix".into(), realtime: 8, e2e: false, speakers: 8, offcheck: 2, insert: "new".into() };
    let v: Vec<String> = std::env::args().collect();
    let mut i = 1;
    if v.get(1).map(|x| x == "cold").unwrap_or(false) {
        a.cold = true;
        i = 2;
    }
    if v.get(1).map(|x| x == "mix").unwrap_or(false) {
        a.mix = true;
        i = 2;
    }
    if v.get(1).map(|x| x == "e2e").unwrap_or(false) {
        a.e2e = true;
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
            "--forced" => a.forced = next.parse().unwrap_or(6),
            "--legacy" => a.legacy = next,
            "--mix" => a.mix_dir = next.into(),
            "--realtime" => a.realtime = next.parse().unwrap_or(8),
            "--speakers" => a.speakers = next.parse().unwrap_or(8),
            "--offcheck" => a.offcheck = next.parse().unwrap_or(2),
            "--insert" => a.insert = next,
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

fn vad_model() -> PathBuf {
    let dir = std::env::temp_dir().join("halo-bench");
    vad::model_path(&dir).expect("vad model")
}

// ------------------------------------------------------------------ engines

/// Which release path an engine runs.
#[derive(Clone, Copy, PartialEq, Debug)]
enum PathKind {
    /// v0.1.8 as released: 0.3 s pads, LLM on physical cores, no draft, wide
    /// token cap, speaker ID beside STT, 12 s live preview every 650 ms, LLM
    /// whenever the gate says so.
    V017,
    /// v0.1.9: hardware tier -> Speed / Balanced / Quality, 0.1 s pads, LLM on
    /// all logical CPUs, draft 4 for big models, tight cap, 1 s budget in
    /// Balanced, no speaker ID at release on 2-core machines, lighter preview.
    V019,
    /// v0.2.0: v0.1.9 + Focus on my voice (windows embedded during the hold,
    /// other voices masked out; the whole-take speaker embedding is replaced
    /// by the window embeddings). With no enrolled profile here it keeps the
    /// dominant voice.
    New,
}

struct Eng {
    stt: Arc<stt::Stt>,
    spk: Arc<speaker::SpeakerId>,
    llm: Arc<llm::Llm>,
    path: PathKind,
    mode: hw::Mode,
    spk_release: bool,
    partials: (f32, u64),
    focus: Option<FocusCfg>,
    /// v0.2.2 chunked speech model (seconds; 0 = whole take).
    chunk: f32,
}

#[derive(Default, Clone, Debug)]
struct Stages {
    vad: f64,
    stt: f64,
    speaker: f64,
    llm: f64,
    punct: f64,
    llm_ran: bool,
    /// Balanced: the LLM was skipped or cut off by the budget, rule text used.
    llm_fallback: bool,
    /// Focus on my voice: time the release waited for the last window
    /// embeddings after the speech model was done (0 when they were ready).
    focus: f64,
    focus_at_release: bool,
}

struct TakeOut {
    release_ms: f64,
    text: String,
    stages: Stages,
}

struct NewTake {
    out: TakeOut,
    outcome: tachys::Outcome,
}

fn make_eng(a: &Args, path: PathKind) -> Eng {
    let parakeet = a.models.join("parakeet-tdt-0.6b-v2-int8");
    let spk_path = a.models.join("3dspeaker_speech_eres2net_sv_en_voxceleb_16k.onnx");
    let mut e = Eng { stt: Arc::new(stt::Stt::new(&parakeet)), spk: Arc::new(speaker::SpeakerId::new(&spk_path)), llm: Arc::new(llm::Llm::new(a.llm.clone())), path, mode: hw::Mode::Quality, spk_release: true, partials: (12.0, 650), focus: None, chunk: 0.0 };
    match path {
        PathKind::V017 => {
            e.stt.set_pad(stt::PAD_V017);
            e.llm.set_opts(llm::Opts::v017());
        }
        PathKind::V019 => {
            let h = hw::detect();
            e.spk_release = !h.low_core();
        }
        PathKind::New => {
            e.spk_release = false;
            e.focus = Some(FocusCfg { spk: e.spk.clone(), profiles: vec![], sens: Sensitivity::Normal, lite: hw::detect().low_core() });
        }
    }
    e
}

/// Launch warm-up as each version does it (models side by side). v0.1.9 also
/// times the speech model and the LLM to pick its tier. Returns load timings
/// and (for New) the measured tier.
fn warm(e: &Eng) -> std::thread::JoinHandle<(Value, Option<hw::Tier>)> {
    let (stt, spk, llm, path) = (e.stt.clone(), e.spk.clone(), e.llm.clone(), e.path);
    std::thread::spawn(move || {
        let t0 = Instant::now();
        let a = std::thread::spawn(move || {
            let _ = stt.warm();
            let t = ms(t0);
            (t, hw::stt_rtf(&stt))
        });
        let b = std::thread::spawn(move || {
            let _ = spk.ensure_loaded();
            ms(t0)
        });
        let llm2 = llm.clone();
        let c = std::thread::spawn(move || {
            let _ = llm2.warm_up();
            ms(t0)
        });
        let (sa, rtf) = a.join().unwrap();
        let (sb, sc) = (b.join().unwrap(), c.join().unwrap());
        let calib = llm.calib();
        let tier = if path != PathKind::V017 { Some(hw::detect().tier(rtf, calib.map(|c| c.prompt_ms_per_token))) } else { None };
        (json!({ "stt_ready_ms": round1(sa), "speaker_ready_ms": round1(sb), "llm_ready_ms": round1(sc), "stt_rtf": rtf.map(|r| (r * 1000.0).round() / 1000.0), "llm_calib": calib, "tier": tier }), tier)
    })
}

/// The release path after the canonical input is built.
fn core_text(e: &Eng, input: &vad::Input, heard: Option<core::Heard>, pending: Pending, st: &mut Stages) -> String {
    let h = match heard {
        Some(h) => h,
        None => core::hear_input(&e.stt, if e.spk_release { Some(&e.spk) } else { None }, input, true).unwrap_or_default(),
    };
    st.stt = h.stt_ms;
    st.speaker = h.speaker_ms;
    st.focus_at_release = matches!(pending, Pending::Running(..));
    let (gate, waited) = pending.wait();
    st.focus = waited;
    let raw = gate.map(|g| g.apply(&h)).unwrap_or_else(|| h.raw.clone());
    if raw.trim().is_empty() {
        return String::new();
    }
    let cmd = text::apply_voice_commands(&raw, &[]);
    let (mut working, _) = text::correct_vocabulary(&cmd.text, &[], &HashMap::new());
    let style = Style::Casual;
    let t = Instant::now();
    if e.mode.llm() && wants_llm(&working) {
        let req = llm::Request { text: &working, style, app: "Notepad", vocab: &[], fixes: &[] };
        st.llm_ran = true;
        match e.mode.llm_budget_ms() {
            None => {
                if let Ok(c) = e.llm.cleanup(&req) {
                    working = c;
                }
            }
            Some(b) => match e.llm.cleanup_within(&req, Duration::from_millis(b)) {
                llm::Within::Done(c) => working = c,
                _ => st.llm_fallback = true,
            },
        }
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
/// dictionary and speaker profiles). The LLM runs unbudgeted here: it's ahead
/// of the release, and the release's own budget decides what it waits for.
fn spec_runner(e: &Eng) -> tachys::Runner<core::Heard> {
    let (stt, spk, llm, mode, spk_release) = (e.stt.clone(), e.spk.clone(), e.llm.clone(), e.mode, e.spk_release);
    Arc::new(move |input: &vad::Input, gate: Option<&focus::Gate>, cancel: &AtomicBool| {
        let h = core::hear_input(&stt, if spk_release { Some(&spk) } else { None }, input, true).ok()?;
        let raw = gate.map(|g| g.apply(&h)).unwrap_or_else(|| h.raw.clone());
        if cancel.load(Ordering::SeqCst) || raw.trim().is_empty() {
            return Some(h);
        }
        let cmd = text::apply_voice_commands(&raw, &[]);
        let (working, _) = text::correct_vocabulary(&cmd.text, &[], &HashMap::new());
        if mode.llm() && wants_llm(&working) {
            let req = llm::Request { text: &working, style: Style::Casual, app: "Notepad", vocab: &[], fixes: &[] };
            if mode.llm_budget_ms().is_some() {
                llm.prefetch(&req); // Balanced: a hit never waits for the LLM
            } else {
                llm.cleanup_with(&req, cancel).ok()?;
            }
        }
        Some(h)
    })
}

/// Play `clip` (+ `quiet` seconds of held quiet) into a live buffer in real
/// time with the live preview running as in the app, then release.
fn take(e: &Eng, vadm: &Path, clip: &[f32], quiet: f32, seed: u64, speculate: bool, rewarm: bool) -> NewTake {
    audio_env(true);
    e.llm.clear_memo(); // each take starts cold, like a new sentence would
    e.stt.clear_memo(); // and Tachys off must transcribe for itself
    let mut a = clip.to_vec();
    a.extend(room_noise((quiet * 16_000.0) as usize, seed));
    let native = upsample(&a);
    let live = audio::Live { buf: Arc::new(Mutex::new(Vec::new())), rate: MIC_RATE };
    if rewarm {
        let (stt, llm) = (e.stt.clone(), e.llm.clone());
        std::thread::spawn(move || {
            let _ = stt.warm();
            llm.rewarm();
        });
    }
    let tach = tachys::Tachys::new(live.clone(), Some(vadm), spec_runner(e), speculate, e.focus.clone(), e.chunk, (e.chunk > 0.0).then(|| e.stt.clone()));
    tach.watch();
    let stop = Arc::new(AtomicBool::new(false));
    {
        let (live, stop, stt, tach) = (live.clone(), stop.clone(), e.stt.clone(), tach.clone());
        let (secs, every) = e.partials;
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            let mut seen = 0;
            while !stop.load(Ordering::SeqCst) {
                let ep = tach.voice_epoch();
                if stt.is_loaded() && !tach.busy() && ep != seen {
                    seen = ep;
                    let snap = live.snapshot_16k(secs);
                    let _ = stt.try_transcribe(&snap);
                }
                std::thread::sleep(Duration::from_millis(every));
            }
        });
    }
    feed(&live, &native);
    let release = Instant::now();
    stop.store(true, Ordering::SeqCst);
    let samples = std::mem::take(&mut *live.buf.lock().unwrap());
    let (input, pending, heard, outcome) = tach.finish(&samples);
    let mut st = Stages { vad: outcome.vad_ms, ..Default::default() };
    let text = core_text(e, &input, heard, pending, &mut st);
    NewTake { out: TakeOut { release_ms: ms(release), text, stages: st }, outcome }
}

fn stage_summary(v: &[Stages]) -> Value {
    let col = |f: fn(&Stages) -> f64| -> Vec<f64> { v.iter().map(f).collect() };
    json!({
        "vad": summary(&col(|s| s.vad)), "stt": summary(&col(|s| s.stt)), "speaker": summary(&col(|s| s.speaker)),
        "llm": summary(&col(|s| s.llm)), "punct": summary(&col(|s| s.punct)), "llm_ran": v.iter().filter(|s| s.llm_ran).count(),
        "focus_wait": summary(&col(|s| s.focus)), "focus_at_release": v.iter().filter(|s| s.focus_at_release).count(),
        "llm_fallback": v.iter().filter(|s| s.llm_fallback).count(), "n": v.len()
    })
}

fn path_of(m: &str) -> PathKind {
    if m == "legacy" || m == "v017" {
        PathKind::V017
    } else if m == "v019" {
        PathKind::V019
    } else {
        PathKind::New
    }
}

/// Resolve v0.1.9's mode the way the app does: the Speed setting (HALO_SPEED,
/// default "auto") against the measured tier.
fn resolve_mode(tier: Option<hw::Tier>) -> hw::Mode {
    let setting = std::env::var("HALO_SPEED").unwrap_or_else(|_| "auto".into());
    hw::Mode::resolve(&setting, tier.unwrap_or_else(|| hw::detect().static_tier()))
}

// ------------------------------------------------------------------ main

fn cold_main(a: &Args) {
    // A fresh process: first press right after launch, models loading while the user talks.
    let clips = load_clips(&a.bench);
    let mut e = make_eng(a, path_of(&a.mode));
    if e.path != PathKind::V017 {
        e.mode = resolve_mode(None); // tier timings aren't in yet on a first press
        e.partials = hw::partials(hw::detect().static_tier());
        e.chunk = hw::chunk_secs(hw::detect().static_tier());
    }
    let vadm = vad_model();
    let t_launch = Instant::now();
    let w = warm(&e);
    let r = take(&e, &vadm, &clips[0].audio, 0.6, 1, true, false).out;
    let total = ms(t_launch);
    let (load, _) = w.join().unwrap();
    eprintln!("[bench] cold {}: first press release->text {:.0} ms, launch->text {:.0} ms, load {}", a.mode, r.release_ms, total, load);
    let out = json!({ "mode": a.mode, "speed_mode": e.mode, "release_to_text_ms": round1(r.release_ms), "launch_to_text_ms": round1(total), "text": r.text, "load": load, "stages": format!("{:?}", r.stages) });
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
    if a.mix {
        return mix_main(&a);
    }
    if a.e2e {
        return e2e::main(&a);
    }
    let clips = load_clips(&a.bench);
    let cleanup_set = load_cleanup(&a.bench);
    let vadm = vad_model();
    let h = hw::detect();
    eprintln!("[bench] {} clips, {} cleanup texts, hw {:?}, llm {}", clips.len(), cleanup_set.len(), h, a.llm.display());
    let mut old = make_eng(&a, path_of(&a.legacy));
    let mut new = make_eng(&a, PathKind::New);
    let (old_load, _) = warm(&old).join().unwrap();
    let (new_load, tier) = warm(&new).join().unwrap();
    new.mode = resolve_mode(tier);
    let tier = tier.unwrap_or_else(|| h.static_tier());
    new.partials = hw::partials(tier);
    new.chunk = hw::chunk_secs(tier);
    if old.path == PathKind::V019 {
        old.mode = new.mode;
        old.partials = new.partials;
    }
    eprintln!("[bench] v0.1.8: stt threads {}, llm {:?} | v0.1.9: stt threads {}, llm {:?}, tier {:?}, mode {:?}, speaker at release {}, load {}", old.stt.threads(), old.llm.opts(), new.stt.threads(), new.llm.opts(), tier, new.mode, new.spk_release, new_load);
    let mut out = json!({
        "label": a.label, "legacy_path": format!("{:?}", old.path), "new_path": "v0.2.2 (chunked speech model; focus on, no profile: dominant voice)", "os": std::env::consts::OS, "hw": h, "tier": tier, "mode": new.mode, "speaker_at_release": new.spk_release,
        "llm": a.llm.file_name().map(|f| f.to_string_lossy().to_string()),
        "warm": { "legacy": old_load, "new": new_load },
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
            let e = if m == "legacy" { &old } else { &new };
            e.llm.clear_memo();
            let mut st = Stages::default();
            let t = Instant::now();
            let tv = Instant::now();
            e.stt.clear_memo();
            let mut tr = vad::VadTracker::new(&vadm, 16_000).unwrap();
            tr.set_min_chunk(e.chunk);
            tr.push(&c.audio);
            let input = vad::canonical_chunks(&c.audio, 16_000, tr.cut_native().filter(|x| *x < c.audio.len()), &tr.chunk_bounds_native());
            st.vad = ms(tv);
            let pending = match &e.focus {
                Some(cfg) => {
                    tr.flush();
                    Pending::Ready(focus::Focus::new(cfg.clone()).gate(tr.audio16(), tr.segments()))
                }
                None => Pending::Off,
            };
            let hyp = core_text(e, &input, None, pending, &mut st);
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

    // Accuracy guard: v0.1.9 WER within 0.5 points of the baseline (v0.1.8's own WER).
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
            let l = take(&old, &vadm, &c.audio, quiet, seed, true, false);
            let on = take(&new, &vadm, &c.audio, quiet, seed, true, false);
            let off = take(&new, &vadm, &c.audio, quiet, seed, false, false);
            eprintln!("[bench] take {} {label}: v0.1.8 {:.0} ms | v0.1.9 tachys on {:.0} ms (hit {}, waited {:.0}) | off {:.0} ms", c.id, l.out.release_ms, on.out.release_ms, on.outcome.hit, on.outcome.waited_ms, off.out.release_ms);
            // A budget fallback depends on timing, so only compare takes where neither fell back.
            if on.out.text != off.out.text && !on.out.stages.llm_fallback && !off.out.stages.llm_fallback {
                mismatches.push(json!({ "id": c.id, "case": label, "on": on.out.text, "off": off.out.text }));
            }
            if quiet > 0.0 {
                hits.1 += 1;
                if on.outcome.hit {
                    hits.0 += 1;
                }
            }
            let (lv, onv, offv) = if quiet > 0.0 { (&mut t_legacy.0, &mut t_on.0, &mut t_off.0) } else { (&mut t_legacy.1, &mut t_on.1, &mut t_off.1) };
            lv.push(l.out.release_ms);
            onv.push(on.out.release_ms);
            offv.push(off.out.release_ms);
            t_legacy.2.push(l.out.stages);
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

    // 2b. Same takes with the LLM forced on (what disfluent speech costs):
    // v0.1.8, v0.1.9 Quality (Tachys on vs off must match), and v0.1.9 in its
    // resolved mode (Balanced: 1 s budget; Speed: no LLM at all).
    FORCE_LLM.store(true, Ordering::SeqCst);
    let nf = n.min(a.forced);
    let auto_mode = new.mode;
    let mut f = HashMap::<String, Vec<f64>>::new();
    let mut f_st = HashMap::<&str, Vec<Stages>>::new();
    let mut f_mism = 0;
    for (i, c) in clips.iter().take(nf).enumerate() {
        let seed = 500 + i as u64;
        for quiet in [1.0f32, 0.0] {
            let q = if quiet > 0.0 { "pause" } else { "nopause" };
            let l = take(&old, &vadm, &c.audio, quiet, seed, true, false);
            new.mode = hw::Mode::Quality;
            let qon = take(&new, &vadm, &c.audio, quiet, seed, true, false);
            let qoff = take(&new, &vadm, &c.audio, quiet, seed, false, false);
            new.mode = auto_mode;
            let am = take(&new, &vadm, &c.audio, quiet, seed, true, false);
            eprintln!("[bench] take {} LLM forced {q}: v0.1.8 {:.0} | v0.1.9 quality on {:.0} / off {:.0} | v0.1.9 {:?} {:.0} ms (fallback {})", c.id, l.out.release_ms, qon.out.release_ms, qoff.out.release_ms, auto_mode, am.out.release_ms, am.out.stages.llm_fallback);
            if qon.out.text != qoff.out.text {
                f_mism += 1;
            }
            for (k, t) in [("legacy", &l), ("quality_on", &qon), ("quality_off", &qoff), ("auto", &am)] {
                f.entry(format!("{k}_{q}")).or_default().push(t.out.release_ms);
                f_st.entry(k).or_default().push(t.out.stages.clone());
            }
        }
    }
    new.mode = auto_mode;
    FORCE_LLM.store(false, Ordering::SeqCst);
    if f_mism > 0 {
        fail.push(format!("Tachys on vs off (LLM forced, Quality) gave different text in {f_mism} takes"));
    }
    let mut fo = serde_json::Map::new();
    for (k, v) in &f {
        fo.insert(k.clone(), summary(v));
    }
    for (k, v) in &f_st {
        fo.insert(format!("stages_{k}"), stage_summary(v));
    }
    fo.insert("n".into(), json!(nf));
    fo.insert("auto_mode".into(), json!(auto_mode));
    fo.insert("quality_on_off_identical".into(), json!(f_mism == 0));
    out["takes_llm_forced"] = Value::Object(fo);

    // 3. Press after idle (each path idles on its own).
    if a.idle_secs > 0 {
        let mut idle = serde_json::Map::new();
        for (m, e) in [("legacy", &old), ("new", &new)] {
            std::thread::sleep(Duration::from_secs(a.idle_secs));
            let r1 = take(e, &vadm, &clips[1].audio, 0.0, 7, true, true).out;
            let r2 = take(e, &vadm, &clips[1].audio, 0.0, 8, true, false).out;
            eprintln!("[bench] {m} after {} s idle (no pause): {:.0} ms, right after: {:.0} ms", a.idle_secs, r1.release_ms, r2.release_ms);
            idle.insert(m.into(), json!({ "release_to_text_ms": round1(r1.release_ms), "next_press_ms": round1(r2.release_ms), "stt_ms": round1(r1.stages.stt), "llm_ms": round1(r1.stages.llm) }));
        }
        out["after_idle"] = json!({ "idle_secs": a.idle_secs, "legacy": idle["legacy"], "new": idle["new"] });
    }

    // 4. Cleanup stage on dictation-style text (bench/cleanup.tsv), per model
    // size: rule-based only, v0.1.8 decoding, v0.1.9 decoding, v0.1.9 with the
    // 1 s budget. Quality = WER against a hand-written good cleanup.
    let mut models = vec![a.llm.clone()];
    if let Some(p) = &a.llm_alt {
        models.push(p.clone());
    }
    let mut cl = serde_json::Map::new();
    for p in &models {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let m = Arc::new(llm::Llm::new(p.clone()));
        let mut per = serde_json::Map::new();
        for variant in ["rules", "v017", "v018", "v018_budget"] {
            match variant {
                "v017" => m.set_opts(llm::Opts { memo: false, ..llm::Opts::v017() }),
                _ => m.set_opts(llm::Opts { memo: false, ..llm::Opts::default() }),
            }
            if variant != "rules" {
                let _ = m.warm_up();
            }
            let mut times = vec![];
            let (mut e_sum, mut n_sum, mut ran, mut fell) = (0, 0, 0, 0);
            let mut outs = vec![];
            for (inp, want) in cleanup_set.iter() {
                let t = Instant::now();
                let gate = variant != "rules" && text::needs_llm(inp, Style::Casual);
                let mut w = inp.clone();
                if gate {
                    ran += 1;
                    let req = llm::Request { text: inp, style: Style::Casual, app: "Notepad", vocab: &[], fixes: &[] };
                    if variant == "v018_budget" {
                        match m.cleanup_within(&req, Duration::from_millis(hw::LLM_BUDGET_MS)) {
                            llm::Within::Done(c) => w = c,
                            _ => fell += 1,
                        }
                    } else {
                        w = m.cleanup(&req).unwrap_or_else(|_| inp.clone());
                    }
                }
                w = text::strip_fillers(&w);
                w = text::grammar_check(&w, Style::Casual).text;
                times.push(ms(t));
                let (er, nn) = word_errors(want, &w);
                e_sum += er;
                n_sum += nn;
                outs.push(json!({ "in": inp, "out": w, "errors": er, "llm": gate }));
            }
            let wer = round1(100.0 * e_sum as f64 / n_sum.max(1) as f64);
            eprintln!("[bench] cleanup {name} {variant}: p50 {:.0} p95 {:.0} ms, cleanup WER {wer:.1}%, LLM ran {ran}/{} (budget fallbacks {fell})", pct(&times, 50.0), pct(&times, 95.0), cleanup_set.len());
            per.insert(variant.into(), json!({ "ms": summary(&times), "cleanup_wer_percent": wer, "llm_ran": ran, "budget_fallbacks": fell, "calib": m.calib(), "outputs": outs }));
        }
        cl.insert(name, Value::Object(per));
        m.unload();
    }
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
    // The first 12 sentences (the v0.1.8 set) keep the grid's run time down.
    let set: Vec<(String, String)> = load_cleanup(Path::new(&v[3])).into_iter().take(12).collect();
    let m = llm::Llm::new(path);
    let logical = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) as i32;
    let physical = halo_engine::physical_cores() as i32;
    let mut base: Vec<String> = vec![];
    for threads in [logical.min(8), physical.clamp(2, 8)] {
        for k in [0usize, 4, 10] {
            m.set_opts(llm::Opts { threads, lookahead: k, memo: false, tight_cap: true });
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

// ------------------------------------------------------------------ mixtures (v0.2.0 focus)

/// One mixture take from bench/mix/takes.tsv.
struct MixTake {
    id: String,
    kind: String,
    target: String,
    audio: Vec<f32>,
    refr: String,
    other: String,
}

fn rms64(a: &[f32]) -> f64 {
    (a.iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>() / a.len().max(1) as f64).sqrt() + 1e-9
}

/// Rebuild a take from its recipe (same as work/proto/spk_eval.py build()):
/// parts: [clip, gap_s, gain_db (, start_s, end_s)], every part scaled so its
/// whole clip has the first clip's RMS times its gain; overlap: [target,
/// other, start_fraction, SIR dB].
fn build_mix(dir: &Path, rec: &Value) -> Vec<f32> {
    let ld = |id: &str| read_flac(&dir.join("clips").join(format!("{id}.flac")));
    if let Some(parts) = rec["parts"].as_array() {
        let mut out = vec![];
        let mut ref_rms = None;
        for p in parts {
            let a = ld(p[0].as_str().unwrap());
            let r = rms64(&a);
            let base = *ref_rms.get_or_insert(r);
            let g = (base / r) * 10f64.powf(p[2].as_f64().unwrap() / 20.0);
            let a = if p.as_array().unwrap().len() > 3 { a[(p[3].as_f64().unwrap() * 16_000.0) as usize..((p[4].as_f64().unwrap() * 16_000.0) as usize).min(a.len())].to_vec() } else { a };
            out.extend(std::iter::repeat(0.0f32).take((p[1].as_f64().unwrap() * 16_000.0) as usize));
            out.extend(a.iter().map(|x| (*x as f64 * g) as f32));
        }
        return out;
    }
    let o = &rec["overlap"];
    let a = ld(o[0].as_str().unwrap());
    let b = ld(o[1].as_str().unwrap());
    let g = (rms64(&a) / rms64(&b)) * 10f64.powf(-o[3].as_f64().unwrap() / 20.0);
    let st = (a.len() as f64 * o[2].as_f64().unwrap()) as usize;
    let n = a.len().max(st + b.len());
    let mut x = vec![0.0f32; n];
    for (i, v) in a.iter().enumerate() {
        x[i] += v;
    }
    for (i, v) in b.iter().enumerate() {
        x[st + i] += (*v as f64 * g) as f32;
    }
    x
}

fn load_mix(dir: &Path) -> (Vec<(String, Vec<String>)>, Vec<MixTake>) {
    let enroll = std::fs::read_to_string(dir.join("enroll.tsv")).expect("enroll.tsv").lines().filter(|l| l.contains('\t')).map(|l| {
        let (s, ids) = l.split_once('\t').unwrap();
        (s.to_string(), ids.split(',').map(|x| x.to_string()).collect())
    }).collect();
    let takes = std::fs::read_to_string(dir.join("takes.tsv")).expect("takes.tsv").lines().filter(|l| !l.trim().is_empty()).map(|l| {
        let f: Vec<&str> = l.split('\t').collect();
        let rec: Value = serde_json::from_str(f[2]).unwrap();
        let first = rec["overlap"][0].as_str().or(rec["parts"][0][0].as_str()).unwrap_or("");
        // The target speaker: the overlap's first clip, else the take id's speaker.
        let target = if rec.get("overlap").is_some() { first.split('-').next().unwrap().to_string() } else { f[0].split('-').nth(1).unwrap().to_string() };
        MixTake { id: f[0].into(), kind: f[1].into(), target, audio: build_mix(dir, &rec), refr: f[3].into(), other: f.get(4).unwrap_or(&"").to_string() }
    }).collect();
    (enroll, takes)
}

/// Word alignment: (errors, hypothesis words that are not correct matches,
/// indices of reference words matched correctly).
fn align_words(r: &[String], h: &[String]) -> (usize, Vec<String>, std::collections::HashSet<usize>) {
    let (n, m) = (r.len(), h.len());
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=m {
        d[0][j] = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + usize::from(r[i - 1] != h[j - 1]));
        }
    }
    let (mut i, mut j) = (n, m);
    let mut extra = vec![];
    let mut hits = std::collections::HashSet::new();
    while i > 0 || j > 0 {
        if i > 0 && j > 0 && d[i][j] == d[i - 1][j - 1] + usize::from(r[i - 1] != h[j - 1]) {
            if r[i - 1] != h[j - 1] {
                extra.push(h[j - 1].clone());
            } else {
                hits.insert(i - 1);
            }
            i -= 1;
            j -= 1;
        } else if j > 0 && d[i][j] == d[i][j - 1] + 1 {
            extra.push(h[j - 1].clone());
            j -= 1;
        } else {
            i -= 1;
        }
    }
    (d[n][m], extra, hits)
}

/// Words of the other speaker that made it into the text (inserted or
/// substituted words found in the other speaker's transcript).
fn leaked(extra: &[String], other: &str) -> usize {
    let mut bag: HashMap<String, usize> = HashMap::new();
    for w in norm_words(other) {
        *bag.entry(w).or_default() += 1;
    }
    extra.iter().filter(|w| match bag.get_mut(*w) {
        Some(c) if *c > 0 => {
            *c -= 1;
            true
        }
        _ => false,
    }).count()
}

/// halo-bench mix: words leaked from another speaker, target WER and
/// false drops, v0.1.9 (no focus) vs v0.2.0 (focus, each sensitivity, and no
/// profile), on LibriSpeech mixtures (bench/mix, built by work/proto/spk_data.py).
/// Then a few takes in real time through Tachys (focus on, enrolled profile):
/// on vs off must give identical text.
fn mix_main(a: &Args) {
    let (enroll, takes) = load_mix(&a.mix_dir);
    let vadm = vad_model();
    let mut e = make_eng(a, PathKind::New);
    e.mode = hw::Mode::Speed; // rule-based cleanup: this run is about the speech model + focus
    let (_load, tier) = warm(&e).join().unwrap();
    e.chunk = hw::chunk_secs(tier.unwrap_or_else(|| hw::detect().static_tier()));
    let mut profiles: HashMap<String, Vec<f32>> = HashMap::new();
    for (s, ids) in &enroll {
        let embs: Vec<Vec<f32>> = ids.iter().filter_map(|id| e.spk.embed(&read_flac(&a.mix_dir.join("clips").join(format!("{id}.flac")))).ok().flatten()).collect();
        profiles.insert(s.clone(), halo_core::voice::centroid(&embs).expect("enrollment"));
    }
    eprintln!("[mix] {} takes, {} enrolled voices", takes.len(), profiles.len());
    const VARIANTS: [&str; 6] = ["v0.1.9", "relaxed", "normal", "strict", "no_profile", "normal_lite"];
    // per (kind, variant): errors, ref words, leaked, other words, false drops, v0.1.9 hits
    let mut agg: std::collections::BTreeMap<(String, &str), [usize; 6]> = Default::default();
    let mut per = vec![];
    let mut gate_ms = vec![];
    let mut gate_ms_lite = vec![];
    let mut stt_ms = vec![];
    for t in &takes {
        let mut tr = vad::VadTracker::new(&vadm, 16_000).unwrap();
        tr.set_min_chunk(e.chunk);
        tr.push(&t.audio);
        let input = vad::canonical_chunks(&t.audio, 16_000, tr.cut_native().filter(|x| *x < t.audio.len()), &tr.chunk_bounds_native());
        tr.flush();
        let ts = Instant::now();
        e.stt.clear_memo();
        let h = core::hear_input(&e.stt, None, &input, true).unwrap_or_default();
        stt_ms.push(ms(ts));
        let r = norm_words(&t.refr);
        let (_, _, base_hits) = align_words(&r, &norm_words(&h.raw));
        let mut row = json!({ "id": t.id, "kind": t.kind, "v0.1.9": h.raw });
        let fx = focus::Focus::new(FocusCfg { spk: e.spk.clone(), profiles: vec![], sens: Sensitivity::Normal, lite: false });
        // Speed tier (weak computers): lite scoring, own cache.
        let fx_lite = focus::Focus::new(FocusCfg { spk: e.spk.clone(), profiles: vec![], sens: Sensitivity::Normal, lite: true });
        for v in VARIANTS {
            let hyp = if v == "v0.1.9" {
                h.raw.clone()
            } else {
                let profs = if v == "no_profile" { vec![] } else { vec![profiles[&t.target].clone()] };
                let tg = Instant::now();
                let g = if v == "normal_lite" {
                    fx_lite.gate_with(tr.audio16(), tr.segments(), &profs, Sensitivity::Normal)
                } else {
                    fx.gate_with(tr.audio16(), tr.segments(), &profs, Sensitivity::parse(if v == "no_profile" { "normal" } else { v }))
                };
                // The first gated variant pays for the embeddings (the rest reuse them).
                if v == "relaxed" {
                    gate_ms.push(ms(tg));
                }
                if v == "normal_lite" {
                    gate_ms_lite.push(ms(tg));
                }
                if v == "normal" {
                    row["windows"] = json!(g.windows.len());
                    row["dropped_s"] = json!((g.decision.dropped_secs * 100.0).round() / 100.0);
                    row["mode"] = json!(g.decision.mode);
                }
                let out = g.apply(&h);
                row[v] = json!(out);
                out
            };
            let (er, extra, hits) = align_words(&r, &norm_words(&hyp));
            let lk = if t.other.is_empty() { 0 } else { leaked(&extra, &t.other) };
            let fd = base_hits.difference(&hits).count();
            let k = agg.entry((t.kind.clone(), v)).or_default();
            for (i, x) in [er, r.len(), lk, norm_words(&t.other).len(), fd, base_hits.len()].into_iter().enumerate() {
                k[i] += x;
            }
        }
        per.push(row);
    }
    let mut table = serde_json::Map::new();
    let mut totals: HashMap<&str, [usize; 6]> = HashMap::new();
    for ((kind, v), x) in &agg {
        let tot = totals.entry(*v).or_default();
        for i in 0..6 {
            tot[i] += x[i];
        }
        let o = table.entry(kind.clone()).or_insert_with(|| json!({}));
        o[*v] = json!({ "target_wer_percent": round2(100.0 * x[0] as f64 / x[1].max(1) as f64), "leaked_words": x[2], "other_words": x[3], "leak_percent": round2(100.0 * x[2] as f64 / x[3].max(1) as f64), "false_drops": x[4], "false_drop_percent": round2(100.0 * x[4] as f64 / x[5].max(1) as f64), "ref_words": x[1] });
        eprintln!("[mix] {kind:18} {v:10} WER {:6.2}%  leak {:3}/{:4} ({:5.1}%)  false drops {:3}/{:4}", 100.0 * x[0] as f64 / x[1].max(1) as f64, x[2], x[3], 100.0 * x[2] as f64 / x[3].max(1) as f64, x[4], x[5]);
    }
    let mut fail: Vec<String> = vec![];
    // Guard: clean single-speaker takes (enrolled voice) no more than 0.5 points worse.
    let clean = |v: &'static str| agg.get(&("clean".to_string(), v)).map(|x| 100.0 * x[0] as f64 / x[1].max(1) as f64).unwrap_or(0.0);
    if clean("normal") > clean("v0.1.9") + 0.5 {
        fail.push(format!("clean mixture takes: focus WER {:.2}% > v0.1.9 {:.2}% + 0.5", clean("normal"), clean("v0.1.9")));
    }
    // Real time through Tachys: focus on with the enrolled profile, on vs off identical.
    let mut mism = vec![];
    let mut rt = vec![];
    let pick: Vec<&MixTake> = takes.iter().filter(|t| t.kind == "interleaved" || t.kind == "short-after-other").take(a.realtime).collect();
    for (i, t) in pick.iter().enumerate() {
        e.focus = Some(FocusCfg { spk: e.spk.clone(), profiles: vec![profiles[&t.target].clone()], sens: Sensitivity::Normal, lite: hw::detect().low_core() });
        for quiet in [1.0f32, 0.0] {
            let on = take(&e, &vadm, &t.audio, quiet, 900 + i as u64, true, false);
            let off = take(&e, &vadm, &t.audio, quiet, 900 + i as u64, false, false);
            eprintln!("[mix] realtime {} quiet {quiet}: on {:.0} ms (hit {}, focus wait {:.0} ms) off {:.0} ms | {}", t.id, on.out.release_ms, on.outcome.hit, on.out.stages.focus, off.out.release_ms, on.out.text);
            if on.out.text != off.out.text {
                mism.push(json!({ "id": t.id, "quiet": quiet, "on": on.out.text, "off": off.out.text }));
            }
            rt.push(json!({ "id": t.id, "quiet": quiet, "on_ms": round1(on.out.release_ms), "hit": on.outcome.hit, "focus_wait_ms": round1(on.out.stages.focus), "focus_hold_ms": round1(on.outcome.focus_hold_ms), "text": on.out.text }));
        }
    }
    if !mism.is_empty() {
        fail.push(format!("focus: Tachys on vs off gave different text in {} takes", mism.len()));
    }
    let tot: serde_json::Map<String, Value> = totals.iter().map(|(v, x)| (v.to_string(), json!({ "target_wer_percent": round2(100.0 * x[0] as f64 / x[1].max(1) as f64), "leak_percent": round2(100.0 * x[2] as f64 / x[3].max(1) as f64), "false_drop_percent": round2(100.0 * x[4] as f64 / x[5].max(1) as f64) }))).collect();
    let out = json!({ "label": a.label, "hw": hw::detect(), "takes": takes.len(), "by_kind": table, "all": tot, "gate_ms_normal": summary(&gate_ms), "gate_ms_lite": summary(&gate_ms_lite), "stt_ms": summary(&stt_ms), "realtime": rt, "tachys_mismatches": mism, "fail": fail, "per_take": per });
    std::fs::write(&a.out, serde_json::to_string_pretty(&out).unwrap()).unwrap();
    eprintln!("[mix] wrote {}", a.out.display());
    if !fail.is_empty() {
        eprintln!("[mix] FAIL: {}", fail.join("; "));
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}
