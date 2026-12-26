//! Live voice activity detection (Silero VAD through sherpa-onnx) and the
//! "canonical quiet tail" that makes speculative transcription possible.
//!
//! The release path never hands the speech model the trailing silence the
//! user held: its input always ends `TAIL` after the last window Silero
//! called voice. So once that much quiet has been heard while the key is
//! still down, the input the release would build is already known, and
//! holding the key longer doesn't change it. (Leading audio is never cut.)

use sherpa_onnx::{LinearResampler, SileroVadModelConfig, VadModelConfig, VoiceActivityDetector};
use std::path::{Path, PathBuf};

pub const RATE: usize = 16_000;
/// Silero's window at 16 kHz.
pub const WINDOW: usize = 512;
/// Quiet kept after the last voiced window (Silero already holds "voice" for
/// MIN_SILENCE after speech stops, so the input ends ~0.45 s after the last word).
pub const TAIL: usize = RATE * 3 / 10;
const MIN_SILENCE: f32 = 0.15;
const THRESHOLD: f32 = 0.4;

const MODEL: &[u8] = include_bytes!("../assets/silero_vad.onnx");

/// Write the bundled Silero model (630 KB, MIT) into `dir` once and return its path.
pub fn model_path(dir: &Path) -> Result<PathBuf, String> {
    let p = dir.join("silero_vad.onnx");
    if std::fs::metadata(&p).map(|m| m.len() as usize == MODEL.len()).unwrap_or(false) {
        return Ok(p);
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join("silero_vad.onnx.tmp");
    std::fs::write(&tmp, MODEL).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())?;
    Ok(p)
}

/// Follows a take as it is recorded (any mic rate) and tracks where voice last was.
pub struct VadTracker {
    vad: VoiceActivityDetector,
    rs: Option<LinearResampler>,
    rate: u32,
    pending: Vec<f32>,
    /// 16 kHz samples seen so far (whole windows).
    seen16: usize,
    /// End (16 kHz sample index) of the last window Silero called voice.
    last_voice16: Option<usize>,
    /// Everything fed to the detector (16 kHz), for "Focus on my voice".
    all16: Vec<f32>,
    /// Closed speech segments (16 kHz sample ranges), in order.
    segs: Vec<(usize, usize)>,
    flushed: bool,
}

impl VadTracker {
    pub fn new(model: &Path, rate: u32) -> Result<Self, String> {
        let cfg = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(model.to_string_lossy().into_owned()),
                threshold: THRESHOLD,
                min_silence_duration: MIN_SILENCE,
                min_speech_duration: 0.1,
                window_size: WINDOW as i32,
                max_speech_duration: 600.0,
            },
            sample_rate: RATE as i32,
            num_threads: 1,
            provider: Some("cpu".into()),
            debug: false,
            ..Default::default()
        };
        let vad = VoiceActivityDetector::create(&cfg, 30.0).ok_or("Couldn't load the voice detector")?;
        let rs = if rate as usize == RATE { None } else { Some(LinearResampler::create(rate as i32, RATE as i32).ok_or("resampler")?) };
        Ok(VadTracker { vad, rs, rate, pending: Vec::new(), seen16: 0, last_voice16: None, all16: Vec::new(), segs: Vec::new(), flushed: false })
    }

    /// Feed newly recorded samples (at the mic rate). Returns true if a new
    /// voiced window was seen.
    pub fn push(&mut self, native: &[f32]) -> bool {
        match &self.rs {
            Some(r) => self.pending.extend(r.resample(native, false)),
            None => self.pending.extend_from_slice(native),
        }
        let mut voiced = false;
        let mut off = 0;
        while self.pending.len() - off >= WINDOW {
            self.vad.accept_waveform(&self.pending[off..off + WINDOW]);
            self.all16.extend_from_slice(&self.pending[off..off + WINDOW]);
            off += WINDOW;
            self.seen16 += WINDOW;
            if self.vad.detected() {
                self.last_voice16 = Some(self.seen16);
                voiced = true;
            }
            self.take_segments();
        }
        self.pending.drain(..off);
        voiced
    }

    fn take_segments(&mut self) {
        while let Some(seg) = self.vad.front() {
            let a = seg.start().max(0) as usize;
            self.segs.push((a, a + seg.n().max(0) as usize));
            self.vad.pop();
        }
    }

    /// Closed speech segments so far (16 kHz sample ranges into `audio16`).
    pub fn segments(&self) -> &[(usize, usize)] {
        &self.segs
    }

    /// Everything the detector heard, at 16 kHz.
    pub fn audio16(&self) -> &[f32] {
        &self.all16
    }

    /// End of the take: close a segment that is still open. Call once, after
    /// the last push (the detector takes no more audio afterwards).
    pub fn flush(&mut self) {
        if !self.flushed {
            self.flushed = true;
            self.vad.flush();
            self.take_segments();
        }
    }

    pub fn heard_voice(&self) -> bool {
        self.last_voice16.is_some()
    }

    /// Where the release input ends, in mic-rate samples (None: no voice heard,
    /// so the whole take is used as before).
    pub fn cut_native(&self) -> Option<usize> {
        let c16 = self.last_voice16? + TAIL;
        Some(((c16 as u64 * self.rate as u64 + RATE as u64 - 1) / RATE as u64) as usize)
    }
}

/// The 16 kHz input the release path hands the models: the take up to the
/// canonical cut (or all of it), resampled in one pass. Pure function of its
/// arguments, so the speculative pass and the release build the same array.
pub fn canonical_input(native: &[f32], rate: u32, cut: Option<usize>) -> Vec<f32> {
    let end = cut.map(|c| c.min(native.len())).unwrap_or(native.len());
    crate::audio::resample(&native[..end], rate)
}
