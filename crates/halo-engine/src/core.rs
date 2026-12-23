//! The heavy front of the release path, shared by the app and halo-bench:
//! speech -> text and the speaker embedding, side by side.

use crate::speaker::SpeakerId;
use crate::stt::Stt;
use std::time::Instant;

#[derive(Debug, Clone, Default)]
pub struct Heard {
    pub raw: String,
    pub embedding: Option<Vec<f32>>,
    pub stt_ms: f64,
    pub speaker_ms: f64,
}

/// Transcribe `samples` (16 kHz) and, when `spk` is given, embed the last
/// 30 s of them. `parallel` runs the two at once (v0.1.6 ran them in series).
pub fn hear(stt: &Stt, spk: Option<&SpeakerId>, samples: &[f32], parallel: bool) -> Result<Heard, String> {
    let tail = &samples[samples.len().saturating_sub(16_000 * 30)..];
    let embed = |s: &SpeakerId| {
        let t = Instant::now();
        let e = s.embed(tail).ok().flatten();
        (e, t.elapsed().as_secs_f64() * 1000.0)
    };
    let transcribe = || {
        let t = Instant::now();
        let r = stt.transcribe(samples);
        (r, t.elapsed().as_secs_f64() * 1000.0)
    };
    let ((raw, stt_ms), (embedding, speaker_ms)) = match (spk, parallel) {
        (Some(s), true) => std::thread::scope(|sc| {
            let h = sc.spawn(|| embed(s));
            let a = transcribe();
            (a, h.join().unwrap_or((None, 0.0)))
        }),
        (Some(s), false) => {
            let a = transcribe();
            (a, embed(s))
        }
        (None, _) => (transcribe(), (None, 0.0)),
    };
    Ok(Heard { raw: raw?, embedding, stt_ms, speaker_ms })
}
