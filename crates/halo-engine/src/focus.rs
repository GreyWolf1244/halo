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

fn embed_into(spk: &SpeakerId, cache: &Mutex<Cache>, audio16: &[f32], wins: &[(usize, usize)]) -> usize {
    let mut n = 0;
    for &w in wins {
        if cache.lock().unwrap().contains_key(&w) {
            continue;
        }
        let a = &audio16[w.0.min(audio16.len())..w.1.min(audio16.len())];
        let e = spk.embed_window(a);
        cache.lock().unwrap().insert(w, (e, rms(a)));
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
    pub fn todo(&self, audio16: &[f32], segs: &[(usize, usize)]) -> Vec<((usize, usize), Vec<f32>)> {
        let c = self.cache.lock().unwrap();
        focus::windows(segs).into_iter().filter(|w| !c.contains_key(w)).map(|w| (w, audio16[w.0.min(audio16.len())..w.1.min(audio16.len())].to_vec())).collect()
    }

    /// Embed windows found by `todo` (while the key is held).
    pub fn embed_todo(&self, todo: Vec<((usize, usize), Vec<f32>)>) {
        if todo.is_empty() {
            return;
        }
        let t = Instant::now();
        for (w, a) in todo {
            let e = self.cfg.spk.embed_window(&a);
            self.cache.lock().unwrap().insert(w, (e, rms(&a)));
        }
        *self.hold_ms.lock().unwrap() += t.elapsed().as_secs_f64() * 1000.0;
    }

    /// Decide now from `segs` (embedding any window still missing, inline).
    pub fn gate(&self, audio16: &[f32], segs: &[(usize, usize)]) -> Gate {
        let wins = focus::windows(segs);
        embed_into(&self.cfg.spk, &self.cache, audio16, &wins);
        decide(&self.cfg, &self.cache, wins)
    }

    /// Decide with other profiles / sensitivity, reusing this take's
    /// embeddings (halo-bench compares settings on the same take).
    pub fn gate_with(&self, audio16: &[f32], segs: &[(usize, usize)], profiles: &[Vec<f32>], sens: Sensitivity) -> Gate {
        let wins = focus::windows(segs);
        embed_into(&self.cfg.spk, &self.cache, audio16, &wins);
        let cfg = FocusCfg { spk: self.cfg.spk.clone(), profiles: profiles.to_vec(), sens };
        decide(&cfg, &self.cache, wins)
    }

    /// Release: decide at once when every window is embedded already, else
    /// embed the rest on a thread (it runs beside the speech model).
    pub fn gate_at_release(&self, audio16: &[f32], segs: &[(usize, usize)]) -> Pending {
        let wins = focus::windows(segs);
        let missing: Vec<(usize, usize)> = {
            let c = self.cache.lock().unwrap();
            wins.iter().filter(|w| !c.contains_key(w)).copied().collect()
        };
        if missing.is_empty() {
            return Pending::Ready(decide(&self.cfg, &self.cache, wins));
        }
        let audio: Vec<((usize, usize), Vec<f32>)> = missing.iter().map(|w| (*w, audio16[w.0.min(audio16.len())..w.1.min(audio16.len())].to_vec())).collect();
        let (cfg, cache) = (self.cfg.clone(), self.cache.clone());
        let started = Instant::now();
        match std::thread::Builder::new().name("halo-focus".into()).spawn(move || {
            for (w, a) in audio {
                let e = cfg.spk.embed_window(&a);
                cache.lock().unwrap().insert(w, (e, rms(&a)));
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
