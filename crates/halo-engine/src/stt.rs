//! Layer 1: speech to text with NVIDIA Parakeet TDT 0.6B v2 (int8) through sherpa-onnx.
//! Also used for live partials: the growing buffer is re-decoded every ~700 ms.

use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A transcript with its tokens and their start times (seconds into the input).
#[derive(Debug, Clone, Default)]
pub struct Timed {
    pub text: String,
    pub tokens: Vec<String>,
    pub times: Vec<f32>,
}

pub struct Stt {
    dir: PathBuf,
    rec: Mutex<Option<OfflineRecognizer>>,
    threads: std::sync::atomic::AtomicI32,
    /// Silence added before and after the take (samples at 16 kHz).
    pad: std::sync::atomic::AtomicUsize,
    /// Real-time factor of recent decodes (f64 bits; 0 = none yet): moving
    /// average over real dictations of 1 s or more, for the hardware tier.
    rtf: std::sync::atomic::AtomicU64,
    /// Real-time factor of the warm-up decode (first run, so pessimistic).
    warm_rtf: std::sync::atomic::AtomicU64,
    /// v0.2.2: recent transcripts by exact audio (chunks transcribed while
    /// the key is held are not transcribed again at release).
    memo: Mutex<std::collections::VecDeque<(u64, usize, Timed)>>,
    /// Audio being transcribed right now through the memo (v0.2.2): a second
    /// caller for the same chunk waits for that answer instead of decoding
    /// it again behind the model lock (the release used to redo a chunk the
    /// chunk worker was halfway through).
    inflight: Mutex<Vec<(u64, usize)>>,
    inflight_cv: std::sync::Condvar,
}

const MEMO: usize = 24;

fn audio_key(samples: &[f32]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    samples.len().hash(&mut h);
    for x in samples {
        x.to_bits().hash(&mut h);
    }
    h.finish()
}

/// v0.1.9: 0.1 s of silence each side (v0.1.7 used 0.3 s). Less audio for the
/// encoder on every decode; WER on the 40 bench clips was no worse (sandbox
/// check: 0.74 % vs 0.89 %, speech model alone).
pub const PAD: usize = 1_600;
pub const PAD_V017: usize = 4_800;

/// v0.1.6's choice: logical CPUs, at most 4.
pub fn legacy_threads() -> i32 {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 4) as i32
}

/// Default: physical cores, at most 4 (hyper-threads share the same vector
/// units, so onnxruntime gains nothing from them).
pub fn default_threads() -> i32 {
    crate::hw::stt_threads()
}

impl Stt {
    /// `dir`: the extracted Parakeet folder (encoder/decoder/joiner.int8.onnx, tokens.txt).
    pub fn new(dir: &Path) -> Self {
        Stt { dir: dir.to_path_buf(), rec: Mutex::new(None), threads: std::sync::atomic::AtomicI32::new(default_threads()), pad: std::sync::atomic::AtomicUsize::new(PAD), rtf: Default::default(), warm_rtf: Default::default(), memo: Default::default(), inflight: Default::default(), inflight_cv: Default::default() }
    }

    pub fn is_loaded(&self) -> bool {
        self.rec.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    pub fn set_pad(&self, n: usize) {
        self.pad.store(n, std::sync::atomic::Ordering::SeqCst);
    }

    /// Speech-model seconds per second of audio over recent real dictations.
    pub fn recent_rtf(&self) -> Option<f64> {
        let v = f64::from_bits(self.rtf.load(std::sync::atomic::Ordering::SeqCst));
        (v > 0.0).then_some(v)
    }

    /// Same for the launch warm-up decode (first run: slower than later ones).
    pub fn warm_rtf(&self) -> Option<f64> {
        let v = f64::from_bits(self.warm_rtf.load(std::sync::atomic::Ordering::SeqCst));
        (v > 0.0).then_some(v)
    }

    fn note_rtf(&self, secs: f64, took: f64) {
        if secs < 1.0 {
            return;
        }
        let r = took / secs;
        let cur = f64::from_bits(self.rtf.load(std::sync::atomic::Ordering::SeqCst));
        let next = if cur > 0.0 { cur * 0.7 + r * 0.3 } else { r };
        self.rtf.store(next.to_bits(), std::sync::atomic::Ordering::SeqCst);
    }

    pub fn threads(&self) -> i32 {
        self.threads.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Change the thread count (reloads the model on next use if it changed).
    pub fn set_threads(&self, n: i32) {
        if self.threads.swap(n, std::sync::atomic::Ordering::SeqCst) != n {
            self.unload();
        }
    }

    /// One short decode so onnxruntime's first-run allocations happen now,
    /// not on the user's first dictation.
    pub fn warm(&self) -> Result<(), String> {
        self.ensure_loaded()?;
        let probe: Vec<f32> = (0..16_000).map(|i| ((i as f32 * 0.0721).sin() * 0.02) + if i % 7 == 0 { 0.01 } else { -0.004 }).collect();
        let t = std::time::Instant::now();
        let r = self.decode(&probe).map(|_| ());
        self.warm_rtf.store(t.elapsed().as_secs_f64().to_bits(), std::sync::atomic::Ordering::SeqCst);
        r
    }

    pub fn unload(&self) {
        if let Ok(mut g) = self.rec.lock() {
            *g = None;
        }
    }

    pub fn ensure_loaded(&self) -> Result<(), String> {
        let mut g = self.rec.lock().map_err(|_| "STT lock poisoned")?;
        if g.is_some() {
            return Ok(());
        }
        if !self.dir.join("encoder.int8.onnx").is_file() {
            return Err("The speech model isn't downloaded yet".into());
        }
        let p = |f: &str| Some(self.dir.join(f).to_string_lossy().into_owned());
        let mut cfg = OfflineRecognizerConfig::default();
        cfg.model_config.transducer = OfflineTransducerModelConfig { encoder: p("encoder.int8.onnx"), decoder: p("decoder.int8.onnx"), joiner: p("joiner.int8.onnx") };
        cfg.model_config.tokens = p("tokens.txt");
        cfg.model_config.model_type = Some("nemo_transducer".into());
        cfg.model_config.provider = Some("cpu".into());
        cfg.model_config.num_threads = self.threads();
        cfg.decoding_method = Some("greedy_search".into());
        let rec = OfflineRecognizer::create(&cfg).ok_or("Couldn't load the speech model")?;
        *g = Some(rec);
        Ok(())
    }

    /// Transcribe 16 kHz mono samples.
    pub fn transcribe(&self, samples: &[f32]) -> Result<String, String> {
        if crate::audio::is_silent(samples) {
            return Ok(String::new());
        }
        let t = std::time::Instant::now();
        let r = self.decode(samples);
        if r.is_ok() {
            self.note_rtf(samples.len() as f64 / 16_000.0, t.elapsed().as_secs_f64());
        }
        r
    }

    fn decode(&self, samples: &[f32]) -> Result<String, String> {
        self.decode_timed(samples).map(|t| t.text)
    }

    /// Transcribe 16 kHz mono samples, with each token's start time (seconds
    /// from the start of `samples`), for "Focus on my voice".
    pub fn transcribe_timed(&self, samples: &[f32]) -> Result<Timed, String> {
        if crate::audio::is_silent(samples) {
            return Ok(Timed::default());
        }
        let t = std::time::Instant::now();
        let r = self.decode_timed(samples);
        if r.is_ok() {
            self.note_rtf(samples.len() as f64 / 16_000.0, t.elapsed().as_secs_f64());
        }
        r
    }

    /// `transcribe_timed`, remembered: the same audio again returns the same
    /// transcript at once (the model is deterministic, so the text is the
    /// same either way).
    pub fn transcribe_memo(&self, samples: &[f32]) -> Result<Timed, String> {
        let k = audio_key(samples);
        let id = (k, samples.len());
        let hit = |me: &Self| me.memo.lock().unwrap().iter().find(|(kk, n, _)| (*kk, *n) == id).map(|(_, _, t)| t.clone());
        {
            let mut f = self.inflight.lock().unwrap();
            loop {
                if let Some(t) = hit(self) {
                    return Ok(t);
                }
                if !f.contains(&id) {
                    f.push(id);
                    break;
                }
                // Someone is decoding this very chunk: wait for its answer.
                f = self.inflight_cv.wait(f).unwrap();
            }
        }
        let r = self.transcribe_timed(samples);
        if let Ok(t) = &r {
            let mut m = self.memo.lock().unwrap();
            if m.len() >= MEMO {
                m.pop_front();
            }
            m.push_back((k, samples.len(), t.clone()));
        }
        self.inflight.lock().unwrap().retain(|x| *x != id);
        self.inflight_cv.notify_all();
        r
    }

    /// Already transcribed (memo hit), without decoding.
    pub fn memo_has(&self, samples: &[f32]) -> bool {
        let k = audio_key(samples);
        self.memo.lock().unwrap().iter().any(|(kk, n, _)| *kk == k && *n == samples.len())
    }

    pub fn clear_memo(&self) {
        self.memo.lock().unwrap().clear();
    }

    fn decode_timed(&self, samples: &[f32]) -> Result<Timed, String> {
        self.ensure_loaded()?;
        let g = self.rec.lock().map_err(|_| "STT lock poisoned")?;
        let rec = g.as_ref().ok_or("Speech model not loaded")?;
        let pad = vec![0.0f32; self.pad.load(std::sync::atomic::Ordering::SeqCst)];
        let mut audio = Vec::with_capacity(samples.len() + pad.len() * 2);
        audio.extend_from_slice(&pad);
        audio.extend_from_slice(samples);
        audio.extend_from_slice(&pad);
        let stream = rec.create_stream();
        stream.accept_waveform(16_000, &audio);
        rec.decode(&stream);
        let Some(r) = stream.get_result() else { return Ok(Timed::default()) };
        let lead = pad.len() as f32 / 16_000.0;
        let times: Vec<f32> = r.timestamps.clone().unwrap_or_default().iter().map(|t| t - lead).collect();
        let (tokens, times) = if times.len() == r.tokens.len() { (r.tokens.clone(), times) } else { (vec![], vec![]) };
        Ok(Timed { text: r.text.trim().to_string(), tokens, times })
    }

    /// Like `transcribe` but never waits for a load or a busy decoder (for live partials).
    pub fn try_transcribe(&self, samples: &[f32]) -> Option<String> {
        if crate::audio::is_silent(samples) {
            return None;
        }
        let g = self.rec.try_lock().ok()?;
        let rec = g.as_ref()?;
        let stream = rec.create_stream();
        stream.accept_waveform(16_000, samples);
        rec.decode(&stream);
        stream.get_result().map(|r| r.text.trim().to_string())
    }
}
