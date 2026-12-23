//! Layer 1: speech to text with NVIDIA Parakeet TDT 0.6B v2 (int8) through sherpa-onnx.
//! Also used for live partials: the growing buffer is re-decoded every ~700 ms.

use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct Stt {
    dir: PathBuf,
    rec: Mutex<Option<OfflineRecognizer>>,
    threads: std::sync::atomic::AtomicI32,
}

/// v0.1.6's choice: logical CPUs, at most 4.
pub fn legacy_threads() -> i32 {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 4) as i32
}

/// Default: physical cores, at most 4 (hyper-threads share the same vector
/// units, so onnxruntime gains nothing from them).
pub fn default_threads() -> i32 {
    crate::physical_cores().clamp(1, 4) as i32
}

impl Stt {
    /// `dir`: the extracted Parakeet folder (encoder/decoder/joiner.int8.onnx, tokens.txt).
    pub fn new(dir: &Path) -> Self {
        Stt { dir: dir.to_path_buf(), rec: Mutex::new(None), threads: std::sync::atomic::AtomicI32::new(default_threads()) }
    }

    pub fn is_loaded(&self) -> bool {
        self.rec.lock().map(|g| g.is_some()).unwrap_or(false)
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
        self.transcribe(&probe).map(|_| ())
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
        self.ensure_loaded()?;
        let g = self.rec.lock().map_err(|_| "STT lock poisoned")?;
        let rec = g.as_ref().ok_or("Speech model not loaded")?;
        let pad = vec![0.0f32; 4_800];
        let mut audio = Vec::with_capacity(samples.len() + pad.len() * 2);
        audio.extend_from_slice(&pad);
        audio.extend_from_slice(samples);
        audio.extend_from_slice(&pad);
        let stream = rec.create_stream();
        stream.accept_waveform(16_000, &audio);
        rec.decode(&stream);
        let text = stream.get_result().map(|r| r.text).unwrap_or_default();
        Ok(text.trim().to_string())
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
