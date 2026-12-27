//! "Focus on my voice" (v0.2.0), engine side: speaker embeddings for the
//! windows of a take (halo_core::focus decides and masks).
//!
//! Windows are embedded while the key is still held, as soon as the voice
//! detector closes a speech segment (Tachys' watcher calls `Focus::catch_up`),
//! so on release only the last segment is left to embed, and that runs beside
//! the speech model. Embeddings are cached by window, so the speculative pass
//! and the release decide from the very same numbers (Tachys on and off give
//! identical text).

use crate::core::Heard;
use crate::speaker::SpeakerId;
use halo_core::focus::{self, Decision, Sensitivity};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// What a take is focused on.
#[derive(Clone)]
pub struct FocusCfg {
    pub spk: Arc<SpeakerId>,
    /// Enrolled voices (centroids). Empty: keep the dominant voice.
    pub profiles: Vec<Vec<f32>>,
    pub sens: Sensitivity,
    /// Speed tier (weak computers): score only the middle 1 s of each window
    /// (windows are 1.25-2.5 s), about a third less embedding work.
    /// Deterministic, so the speculative pass and the release still decide
    /// alike. (Scoring every other window instead halved the work but let
    /// ~17 % of bystander words through on interleaved takes: rejected.)
    pub lite: bool,
}

/// Audio embedded per window in lite mode (1 s; windows under 0.6 s are
/// never judged on their own anyway).
pub const LITE_SPAN: usize = 16_000;

/// The windows to embed and the audio range for each (lite: the middle
/// LITE_SPAN samples). A window planned as None is cached with no embedding
/// and follows its neighbours.
fn plan(lite: bool, wins: &[(usize, usize)]) -> Vec<((usize, usize), Option<(usize, usize)>)> {
    let mut out = Vec::with_capacity(wins.len());
    for &w in wins {
        if !lite {
            out.push((w, Some(w)));
        } else {
            let len = w.1.saturating_sub(w.0);
            let r = if len > LITE_SPAN { let s = w.0 + (len - LITE_SPAN) / 2; (s, s + LITE_SPAN) } else { w };
            out.push((w, Some(r)));
        }
    }
    out
}

fn slice(audio16: &[f32], r: (usize, usize)) -> &[f32] {
    &audio16[r.0.min(audio16.len())..r.1.min(audio16.len())]
}

/// The decision for one take, and the windows it is about.
#[derive(Debug, Clone, PartialEq)]
pub struct Gate {
    pub windows: Vec<(usize, usize)>,
    pub decision: Decision,
}

impl Gate {
    /// The transcript with other voices' words taken out.
    pub fn apply(&self, h: &Heard) -> String {
        focus::mask(&h.raw, &h.tokens, &h.times, &self.windows, &self.decision)
    }
}

type Cache = HashMap<(usize, usize), (Option<Vec<f32>>, f32)>;

pub struct Focus {
    pub cfg: FocusCfg,
    cache: Arc<Mutex<Cache>>,
    /// Time spent embedding while the key was held.
    pub hold_ms: Mutex<f64>,
}

fn rms(a: &[f32]) -> f32 {
    if a.is_empty() {
        return 0.0;
    }
    (a.iter().map(|x| x * x).sum::<f32>() / a.len() as f32).sqrt()
}

fn embed_into(spk: &SpeakerId, lite: bool, cache: &Mutex<Cache>, audio16: &[f32], wins: &[(usize, usize)]) -> usize {
    let mut n = 0;
    for (w, r) in plan(lite, wins) {
        if cache.lock().unwrap().contains_key(&w) {
            continue;
        }
        let e = r.and_then(|r| spk.embed_window(slice(audio16, r)));
        cache.lock().unwrap().insert(w, (e, rms(slice(audio16, w))));
        n += 1;
    }
    n
}

fn decide(cfg: &FocusCfg, cache: &Mutex<Cache>, wins: Vec<(usize, usize)>) -> Gate {
    let c = cache.lock().unwrap();
    let embs: Vec<Option<Vec<f32>>> = wins.iter().map(|w| c.get(w).and_then(|x| x.0.clone())).collect();
    let energy: Vec<f32> = wins.iter().map(|w| c.get(w).map(|x| x.1).unwrap_or(0.0)).collect();
    let decision = focus::decide(&wins, &embs, &energy, &cfg.profiles, cfg.sens);
    Gate { windows: wins, decision }
}

/// A gate being computed beside the speech model (release without a pause:
/// the last segment still has to be embedded).
pub enum Pending {
    Off,
    Ready(Gate),
    Running(std::thread::JoinHandle<Gate>, Instant),
}

impl Pending {
    /// The gate, waiting for it if it's still being computed. Also returns
    /// the time spent waiting (ms).
    pub fn wait(self) -> (Option<Gate>, f64) {
        match self {
            Pending::Off => (None, 0.0),
            Pending::Ready(g) => (Some(g), 0.0),
            Pending::Running(h, _) => {
                let t = Instant::now();
                let g = h.join().ok();
                (g, t.elapsed().as_secs_f64() * 1000.0)
            }
        }
    }
}

impl Focus {
    pub fn new(cfg: FocusCfg) -> Self {
        Focus { cfg, cache: Default::default(), hold_ms: Mutex::new(0.0) }
    }

    /// Windows of the closed segments that still need an embedding, with
    /// their audio (copied, so the caller can embed without holding locks).
    pub fn todo(&self, audio16: &[f32], segs: &[(usize, usize)]) -> Vec<((usize, usize), Option<Vec<f32>>, f32)> {
        let c = self.cache.lock().unwrap();
        plan(self.cfg.lite, &focus::windows(segs)).into_iter().filter(|(w, _)| !c.contains_key(w)).map(|(w, r)| (w, r.map(|r| slice(audio16, r).to_vec()), rms(slice(audio16, w)))).collect()
    }

    /// The newest window's embedding so far (v0.2.2: the live speaker chip
    /// reads this instead of embedding the take again while focus is on).
    pub fn latest(&self) -> Option<Vec<f32>> {
        let c = self.cache.lock().unwrap();
        c.iter().filter(|(_, v)| v.0.is_some()).max_by_key(|(w, _)| w.0).and_then(|(_, v)| v.0.clone())
    }

    /// Embed windows found by `todo` (while the key is held).
    pub fn embed_todo(&self, todo: Vec<((usize, usize), Option<Vec<f32>>, f32)>) {
        if todo.is_empty() {
            return;
        }
        let t = Instant::now();
        for (w, a, energy) in todo {
            let e = a.and_then(|a| self.cfg.spk.embed_window(&a));
            self.cache.lock().unwrap().insert(w, (e, energy));
        }
        *self.hold_ms.lock().unwrap() += t.elapsed().as_secs_f64() * 1000.0;
    }

    /// Decide now from `segs` (embedding any window still missing, inline).
    pub fn gate(&self, audio16: &[f32], segs: &[(usize, usize)]) -> Gate {
        let wins = focus::windows(segs);
        embed_into(&self.cfg.spk, self.cfg.lite, &self.cache, audio16, &wins);
        decide(&self.cfg, &self.cache, wins)
    }

    /// Decide with other profiles / sensitivity, reusing this take's
    /// embeddings (halo-bench compares settings on the same take).
    pub fn gate_with(&self, audio16: &[f32], segs: &[(usize, usize)], profiles: &[Vec<f32>], sens: Sensitivity) -> Gate {
        let wins = focus::windows(segs);
        embed_into(&self.cfg.spk, self.cfg.lite, &self.cache, audio16, &wins);
        let cfg = FocusCfg { spk: self.cfg.spk.clone(), profiles: profiles.to_vec(), sens, lite: self.cfg.lite };
        decide(&cfg, &self.cache, wins)
    }

    /// Release: decide at once when every window is embedded already, else
    /// embed the rest on a thread (it runs beside the speech model).
    pub fn gate_at_release(&self, audio16: &[f32], segs: &[(usize, usize)]) -> Pending {
        let wins = focus::windows(segs);
        let audio: Vec<((usize, usize), Option<Vec<f32>>, f32)> = self.todo(audio16, segs);
        if audio.is_empty() {
            return Pending::Ready(decide(&self.cfg, &self.cache, wins));
        }
        let (cfg, cache) = (self.cfg.clone(), self.cache.clone());
        let started = Instant::now();
        match std::thread::Builder::new().name("halo-focus".into()).spawn(move || {
            for (w, a, energy) in audio {
                let e = a.and_then(|a| cfg.spk.embed_window(&a));
                cache.lock().unwrap().insert(w, (e, energy));
            }
            decide(&cfg, &cache, wins)
        }) {
            Ok(h) => Pending::Running(h, started),
            Err(_) => Pending::Off,
        }
    }
}

/// One-shot gate for a whole recording (no hold), used by halo-bench's batch
/// and mixture runs: segments from a fresh voice detector over `audio16`.
pub fn gate_offline(cfg: &FocusCfg, vad_model: &std::path::Path, audio16: &[f32]) -> Option<Gate> {
    let mut tr = crate::vad::VadTracker::new(vad_model, 16_000).ok()?;
    tr.push(audio16);
    tr.flush();
    let f = Focus::new(cfg.clone());
    Some(f.gate(tr.audio16(), tr.segments()))
}

#[cfg(test)]
mod tests {
    use super::plan;

    #[test]
    fn lite_plan_scores_every_window_middle_span() {
        // one 5 s segment (4 windows) then a separate 1 s segment
        let wins = halo_core::focus::windows(&[(0, 80_000), (100_000, 116_000)]);
        let full = plan(false, &wins);
        assert!(full.iter().all(|(w, r)| Some(*w) == *r));
        let lite = plan(true, &wins);
        let scored: Vec<bool> = lite.iter().map(|(_, r)| r.is_some()).collect();
        assert_eq!(scored, vec![true, true, true, true, true]);
        for (w, r) in &lite {
            if let Some(r) = r {
                assert!(r.0 >= w.0 && r.1 <= w.1 && r.1 - r.0 <= super::LITE_SPAN);
            }
        }
    }
}
