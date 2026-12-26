//! Tachys: speculative transcription while the key is still held (the idea
//! from Archer's Scribe, ported to Halo's CPU pipeline).
//!
//! People usually stop talking a moment before they let go of the key. While
//! the key is down, a watcher feeds the live take to the voice detector; once
//! the canonical quiet tail (vad::TAIL) has been heard after the last word,
//! the input the release would build is known, so the whole heavy pipeline
//! (speech model, speaker, LLM cleanup) runs on it in the background. On
//! release the input is built again: if it is the very same array, the
//! finished (or still running) result is used; otherwise it is thrown away
//! and the normal pass runs. The model never sees half a sentence, and the
//! text is identical either way (CI checks Tachys on vs off).

use crate::audio::Live;
use crate::focus::{Focus, FocusCfg, Gate, Pending};
use crate::vad::{self, VadTracker};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The heavy part of the release path, run on a canonical input and the
/// take's focus decision (None when "Focus on my voice" is off). It must be a
/// pure function of those (side effects wait for the release), and should
/// give up early when `cancel` is set.
pub type Runner<T> = Arc<dyn Fn(&[f32], Option<&Gate>, &AtomicBool) -> Option<T> + Send + Sync>;

struct Job<T> {
    cut: usize,
    input: Arc<Vec<f32>>,
    gate: Option<Gate>,
    cancel: Arc<AtomicBool>,
    slot: Arc<(Mutex<Option<Option<T>>>, Condvar)>,
    handle: Option<JoinHandle<()>>,
    started: Instant,
}

impl<T> Job<T> {
    fn done(&self) -> bool {
        self.slot.0.lock().unwrap().is_some()
    }
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Outcome {
    /// The release input matched a speculative pass.
    pub hit: bool,
    /// Time spent waiting for that pass to finish after release (0 when it was done).
    pub waited_ms: f64,
    /// Speculative passes started during the take (stale ones included).
    pub started: u32,
    /// Seconds of trailing audio cut off by the canonical tail.
    pub trimmed_secs: f32,
    /// Time to bring the voice detector up to date and build the input.
    pub vad_ms: f64,
    /// Focus on my voice: ms spent embedding windows while the key was held,
    /// and whether the release still had windows to embed.
    pub focus_hold_ms: f64,
    pub focus_at_release: bool,
}

struct Inner<T> {
    vad: Option<VadTracker>,
    consumed: usize,
    job: Option<Job<T>>,
    started: u32,
}

pub struct Tachys<T: Send + 'static> {
    live: Live,
    runner: Runner<T>,
    speculate: bool,
    focus: Option<Focus>,
    inner: Mutex<Inner<T>>,
    stop: Arc<AtomicBool>,
    watcher: Mutex<Option<JoinHandle<()>>>,
    /// Bumped whenever a new voiced window is heard.
    epoch: std::sync::atomic::AtomicU64,
}

impl<T: Send + 'static> Tachys<T> {
    /// `speculate` false keeps the canonical input (same text) but never runs
    /// ahead: that is "Tachys off" for A/B runs. With no voice detector model
    /// the whole take is used, as before.
    ///
    /// `focus`: "Focus on my voice" (needs the voice detector; ignored without it).
    pub fn new(live: Live, vad_model: Option<&Path>, runner: Runner<T>, speculate: bool, focus: Option<FocusCfg>) -> Arc<Self> {
        let vad = vad_model.and_then(|m| VadTracker::new(m, live.rate).map_err(|e| eprintln!("[halo] vad: {e}")).ok());
        let focus = if vad.is_some() { focus.map(Focus::new) } else { None };
        Arc::new(Tachys { live, runner, speculate, focus, inner: Mutex::new(Inner { vad, consumed: 0, job: None, started: 0 }), stop: Arc::new(AtomicBool::new(false)), watcher: Mutex::new(None), epoch: Default::default() })
    }

    /// Start the watcher (every 40 ms while the key is held).
    pub fn watch(self: &Arc<Self>) {
        let me = self.clone();
        let h = std::thread::Builder::new()
            .name("halo-tachys".into())
            .spawn(move || {
                while !me.stop.load(Ordering::SeqCst) {
                    me.tick();
                    std::thread::sleep(Duration::from_millis(40));
                }
            })
            .ok();
        *self.watcher.lock().unwrap() = h;
    }

    /// Changes whenever new speech is heard. Live partials decode only when it
    /// changed (nothing new to show otherwise), so they don't hold the speech
    /// model just as a pause lets the speculative pass start.
    pub fn voice_epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    /// The voice detector loaded (without it the whole take is used and nothing runs ahead).
    pub fn has_vad(&self) -> bool {
        self.inner.lock().unwrap().vad.is_some()
    }

    /// A speculative pass is running (live partials stay out of its way).
    pub fn busy(&self) -> bool {
        self.inner.lock().unwrap().job.as_ref().map(|j| !j.done()).unwrap_or(false)
    }

    fn catch_up(&self, g: &mut Inner<T>) -> bool {
        let new: Vec<f32> = {
            let b = self.live.buf.lock().unwrap();
            if b.len() <= g.consumed {
                return false;
            }
            b[g.consumed..].to_vec()
        };
        g.consumed += new.len();
        match g.vad.as_mut() {
            Some(v) => v.push(&new),
            None => false,
        }
    }

    pub fn tick(&self) {
        let todo = {
            let mut g = self.inner.lock().unwrap();
            let voiced = self.catch_up(&mut g);
            if voiced {
                self.epoch.fetch_add(1, Ordering::SeqCst);
                // They're talking again: whatever ran ahead is stale.
                if let Some(j) = &g.job {
                    j.cancel.store(true, Ordering::SeqCst);
                }
            }
            match (&self.focus, g.vad.as_ref()) {
                (Some(f), Some(v)) => f.todo(v.audio16(), v.segments()),
                _ => vec![],
            }
        };
        // Embed newly closed speech segments while the key is held (no lock held).
        if let Some(f) = &self.focus {
            f.embed_todo(todo);
        }
        let mut g = self.inner.lock().unwrap();
        if !self.speculate {
            return;
        }
        let Some(cut) = g.vad.as_ref().and_then(|v| v.cut_native()) else { return };
        if g.consumed < cut {
            return; // the quiet tail hasn't been heard yet
        }
        let gate = match (&self.focus, g.vad.as_ref()) {
            (Some(f), Some(v)) => Some(f.gate(v.audio16(), v.segments())),
            _ => None,
        };
        if let Some(j) = &g.job {
            if j.cut == cut && j.gate == gate && !j.cancel.load(Ordering::SeqCst) {
                return; // already running (or done) for exactly this input
            }
            j.cancel.store(true, Ordering::SeqCst);
        }
        let input = {
            let b = self.live.buf.lock().unwrap();
            vad::canonical_input(&b[..cut.min(b.len())], self.live.rate, Some(cut))
        };
        let prev = g.job.take();
        g.started += 1;
        g.job = Some(self.spawn(cut, input, gate, prev));
    }

    fn spawn(&self, cut: usize, input: Vec<f32>, gate: Option<Gate>, prev: Option<Job<T>>) -> Job<T> {
        let input = Arc::new(input);
        let g2 = gate.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let slot: Arc<(Mutex<Option<Option<T>>>, Condvar)> = Arc::new((Mutex::new(None), Condvar::new()));
        let (i2, c2, s2, run) = (input.clone(), cancel.clone(), slot.clone(), self.runner.clone());
        let handle = std::thread::Builder::new()
            .name("halo-tachys-pass".into())
            .spawn(move || {
                // One pass at a time: a stale one finishes (or gives up) first.
                if let Some(mut p) = prev {
                    if let Some(h) = p.handle.take() {
                        let _ = h.join();
                    }
                }
                let r = if c2.load(Ordering::SeqCst) { None } else { run(&i2, g2.as_ref(), &c2) };
                let r = if c2.load(Ordering::SeqCst) { None } else { r };
                *s2.0.lock().unwrap() = Some(r);
                s2.1.notify_all();
            })
            .ok();
        Job { cut, input, gate, cancel, slot, handle, started: Instant::now() }
    }

    /// The key was released and the recorder stopped; `all` is the whole take
    /// at the mic rate. Returns the canonical input, the focus decision (ready,
    /// or still embedding the last segment beside the speech model) and, on a
    /// hit, the speculative result (waiting for it if it is still running).
    pub fn finish(&self, all: &[f32]) -> (Vec<f32>, Pending, Option<T>, Outcome) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.watcher.lock().unwrap().take() {
            let _ = h.join();
        }
        let t = Instant::now();
        let mut g = self.inner.lock().unwrap();
        if all.len() > g.consumed {
            let rest = all[g.consumed..].to_vec();
            g.consumed = all.len();
            if let Some(v) = g.vad.as_mut() {
                if v.push(&rest) {
                    if let Some(j) = &g.job {
                        j.cancel.store(true, Ordering::SeqCst);
                    }
                }
            }
        }
        let cut = g.vad.as_ref().and_then(|v| v.cut_native()).filter(|c| *c < all.len());
        let input = vad::canonical_input(all, self.live.rate, cut);
        let pending = match self.focus.as_ref() {
            Some(f) => {
                let v = g.vad.as_mut().unwrap();
                v.flush();
                f.gate_at_release(v.audio16(), v.segments())
            }
            None => Pending::Off,
        };
        let mut out = Outcome { started: g.started, trimmed_secs: cut.map(|c| (all.len() - c) as f32 / self.live.rate as f32).unwrap_or(0.0), vad_ms: t.elapsed().as_secs_f64() * 1000.0, ..Default::default() };
        if let Some(f) = &self.focus {
            out.focus_hold_ms = *f.hold_ms.lock().unwrap();
            out.focus_at_release = matches!(pending, Pending::Running(..));
        }
        let Some(mut job) = g.job.take() else { return (input, pending, None, out) };
        drop(g);
        let gate_now = match &pending {
            Pending::Ready(gt) => Some(gt.clone()),
            _ => None,
        };
        let same_gate = match &pending {
            Pending::Off => job.gate.is_none(),
            Pending::Ready(_) => job.gate == gate_now,
            Pending::Running(..) => false, // windows the pass never saw
        };
        if *job.input != input || !same_gate || job.cancel.load(Ordering::SeqCst) {
            job.cancel.store(true, Ordering::SeqCst);
            return (input, pending, None, out); // stale; it winds down on its own
        }
        let w = Instant::now();
        let r = {
            let (m, cv) = &*job.slot;
            let mut s = m.lock().unwrap();
            while s.is_none() {
                s = cv.wait(s).unwrap();
            }
            s.take().unwrap()
        };
        if let Some(h) = job.handle.take() {
            let _ = h.join();
        }
        out.waited_ms = w.elapsed().as_secs_f64() * 1000.0;
        out.hit = r.is_some();
        let _ = job.started;
        (input, pending, r, out)
    }

    /// Esc / cancel: stop everything, drop any pass.
    pub fn abort(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = &self.inner.lock().unwrap().job {
            j.cancel.store(true, Ordering::SeqCst);
        }
    }
}
