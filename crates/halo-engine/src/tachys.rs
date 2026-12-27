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
use crate::stt::Stt;
use crate::vad::{self, Input, VadTracker};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The heavy part of the release path, run on a canonical input and the
/// take's focus decision (None when "Focus on my voice" is off). It must be a
/// pure function of those (side effects wait for the release), and should
/// give up early when `cancel` is set.
pub type Runner<T> = Arc<dyn Fn(&Input, Option<&Gate>, &AtomicBool) -> Option<T> + Send + Sync>;

struct Job<T> {
    cut: usize,
    input: Arc<Input>,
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
    /// v0.2.2 chunking: chunks in the release input, and how many of them the
    /// speech model had already done while the key was held.
    pub chunks: u32,
    pub chunks_ready: u32,
}

struct Inner<T> {
    vad: Option<VadTracker>,
    consumed: usize,
    job: Option<Job<T>>,
    started: u32,
    /// Chunks handed to the speech model while the key is held (in order, one at a time).
    chunks_sent: usize,
    chunk_worker: Option<JoinHandle<()>>,
}

pub struct Tachys<T: Send + 'static> {
    live: Live,
    runner: Runner<T>,
    speculate: bool,
    focus: Option<Focus>,
    stt: Option<Arc<Stt>>,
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
    ///
    /// `chunk_secs` (v0.2.2): the speech model hears takes in chunks of at
    /// least this long, cut in the middle of pauses (0 = the whole take at
    /// once, as before). With `stt` given and `speculate` on, each chunk is
    /// transcribed as soon as the next word after it starts, so on release
    /// only the last chunk is left. Chunks are cut the same way with
    /// speculation on or off, so the text is the same.
    pub fn new(live: Live, vad_model: Option<&Path>, runner: Runner<T>, speculate: bool, focus: Option<FocusCfg>, chunk_secs: f32, stt: Option<Arc<Stt>>) -> Arc<Self> {
        let mut vad = vad_model.and_then(|m| VadTracker::new(m, live.rate).map_err(|e| eprintln!("[halo] vad: {e}")).ok());
        if let Some(v) = vad.as_mut() {
            v.set_min_chunk(chunk_secs);
        }
        let focus = if vad.is_some() { focus.map(Focus::new) } else { None };
        Arc::new(Tachys { live, runner, speculate, focus, stt, inner: Mutex::new(Inner { vad, consumed: 0, job: None, started: 0, chunks_sent: 0, chunk_worker: None }), stop: Arc::new(AtomicBool::new(false)), watcher: Mutex::new(None), epoch: Default::default() })
    }

    /// Start the watcher (every 40 ms while the key is held).
    pub fn watch(self: &Arc<Self>) {
        let me = self.clone();
        let h = std::thread::Builder::new()
            .name("halo-tachys".into())
            .spawn(move || {
                while !me.stop.load(Ordering::SeqCst) {
                    me.tick();
                    // Woken at once by finish() (v0.2.2: the release no
                    // longer waits out the rest of this sleep).
                    std::thread::park_timeout(Duration::from_millis(40));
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

    /// Focus on my voice is on for this take.
    pub fn has_focus(&self) -> bool {
        self.focus.is_some()
    }

    /// Focus: the newest window embedding (for the live speaker chip).
    pub fn focus_latest(&self) -> Option<Vec<f32>> {
        self.focus.as_ref().and_then(|f| f.latest())
    }

    /// A speculative pass is running (live partials stay out of its way).
    pub fn busy(&self) -> bool {
        let g = self.inner.lock().unwrap();
        g.job.as_ref().map(|j| !j.done()).unwrap_or(false) || g.chunk_worker.as_ref().map(|h| !h.is_finished()).unwrap_or(false)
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
        self.send_chunks(&mut g);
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
            let bounds = g.vad.as_ref().map(|v| v.chunk_bounds_native()).unwrap_or_default();
            vad::canonical_chunks(&b[..cut.min(b.len())], self.live.rate, Some(cut), &bounds)
        };
        let prev = g.job.take();
        g.started += 1;
        g.job = Some(self.spawn(cut, input, gate, prev));
    }

    /// Closed chunks (everything before a boundary) to the speech model, one
    /// at a time, on a worker that stays out of a running pass's way (the
    /// model is shared; its memo keeps the answers for the release).
    fn send_chunks(&self, g: &mut Inner<T>) {
        let Some(stt) = self.stt.clone() else { return };
        let bounds = match g.vad.as_ref() {
            Some(v) => v.chunk_bounds_native(),
            None => return,
        };
        if bounds.len() <= g.chunks_sent {
            return;
        }
        let mut todo = vec![];
        {
            let b = self.live.buf.lock().unwrap();
            for k in g.chunks_sent..bounds.len() {
                let a = if k == 0 { 0 } else { bounds[k - 1] };
                let e = bounds[k].min(b.len());
                if e > a {
                    todo.push(crate::audio::resample(&b[a..e], self.live.rate));
                }
            }
        }
        g.chunks_sent = bounds.len();
        let prev = g.chunk_worker.take();
        g.chunk_worker = std::thread::Builder::new()
            .name("halo-chunks".into())
            .spawn(move || {
                if let Some(p) = prev {
                    let _ = p.join();
                }
                for c in todo {
                    let _ = stt.transcribe_memo(&c);
                }
            })
            .ok();
    }

    fn spawn(&self, cut: usize, input: Input, gate: Option<Gate>, prev: Option<Job<T>>) -> Job<T> {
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
    pub fn finish(&self, all: &[f32]) -> (Input, Pending, Option<T>, Outcome) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.watcher.lock().unwrap().take() {
            h.thread().unpark();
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
        let bounds = g.vad.as_ref().map(|v| v.chunk_bounds_native()).unwrap_or_default();
        let input = vad::canonical_chunks(all, self.live.rate, cut, &bounds);
        let pending = match self.focus.as_ref() {
            Some(f) => {
                let v = g.vad.as_mut().unwrap();
                v.flush();
                f.gate_at_release(v.audio16(), v.segments())
            }
            None => Pending::Off,
        };
        let chunks_ready = match &self.stt {
            Some(s) => input.chunks.iter().filter(|c| s.memo_has(c)).count() as u32,
            None => 0,
        };
        let mut out = Outcome { chunks: input.chunks.len() as u32, chunks_ready, started: g.started, trimmed_secs: cut.map(|c| (all.len() - c) as f32 / self.live.rate as f32).unwrap_or(0.0), vad_ms: t.elapsed().as_secs_f64() * 1000.0, ..Default::default() };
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
