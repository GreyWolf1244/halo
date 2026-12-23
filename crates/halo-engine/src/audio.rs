//! Microphone capture with cpal. The stream lives on its own thread (cpal
//! streams aren't Send everywhere). Samples are downmixed to mono into a
//! shared buffer so the pipeline can read live partials and the level meter
//! while recording; everything is resampled to 16 kHz for the models.
//!
//! v0.1.7: the stream stays open for LINGER after a take, so a press inside
//! it captures at once (no device start) and gets PRE_ROLL of audio from just
//! before the key went down.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const TARGET_RATE: u32 = 16_000;
/// Hard cap so a stuck key can't record forever (5 minutes).
const MAX_SECONDS: usize = 300;

#[derive(Clone)]
pub struct Live {
    pub buf: Arc<Mutex<Vec<f32>>>,
    pub rate: u32,
}

impl Live {
    /// RMS of the most recent `ms` of audio, scaled to a friendly 0..1.
    pub fn level(&self, ms: u32) -> f32 {
        let b = self.buf.lock().unwrap();
        let n = (self.rate as usize * ms as usize / 1000).max(1);
        let tail = &b[b.len().saturating_sub(n)..];
        if tail.is_empty() {
            return 0.0;
        }
        let rms = (tail.iter().map(|x| x * x).sum::<f32>() / tail.len() as f32).sqrt();
        // ~-50 dBFS -> 0, ~-10 dBFS -> 1
        let db = 20.0 * rms.max(1e-6).log10();
        ((db + 50.0) / 40.0).clamp(0.0, 1.0)
    }

    pub fn seconds(&self) -> f32 {
        self.buf.lock().unwrap().len() as f32 / self.rate as f32
    }

    /// Copy of the last `max_secs` seconds, at 16 kHz.
    pub fn snapshot_16k(&self, max_secs: f32) -> Vec<f32> {
        let b = self.buf.lock().unwrap();
        let n = (self.rate as f32 * max_secs) as usize;
        let tail = b[b.len().saturating_sub(n)..].to_vec();
        drop(b);
        resample(&tail, self.rate)
    }
}

/// After a take the microphone stays open this long, so a quick next press
/// starts capturing at once and gets a little audio from just before it.
pub const LINGER: Duration = Duration::from_millis(2000);
/// Audio from just before a press that lands inside the linger.
pub const PRE_ROLL: Duration = Duration::from_millis(300);

/// HALO_MIC_LINGER=0 turns the linger off (v0.1.6 behaviour; A/B runs).
fn linger_on() -> bool {
    std::env::var("HALO_MIC_LINGER").map(|v| v != "0").unwrap_or(true)
}

enum Ctl {
    /// A take started: stay open.
    Take,
    /// The take ended: close after LINGER unless another take starts.
    Release,
    Close,
}

struct Shared {
    /// Where the current take's audio goes (None between takes).
    take: Mutex<Option<Arc<Mutex<Vec<f32>>>>>,
    /// The last moments of audio, for pre-roll.
    ring: Mutex<std::collections::VecDeque<f32>>,
    broken: AtomicBool,
    closed: AtomicBool,
}

/// One open input stream, reused by takes that start while it lingers.
struct Engine {
    device: Option<String>,
    rate: u32,
    ctl: Mutex<mpsc::Sender<Ctl>>,
    shared: Arc<Shared>,
}

static ENGINE: Mutex<Option<Arc<Engine>>> = Mutex::new(None);

pub struct Recorder {
    engine: Option<Arc<Engine>>,
    pub live: Live,
    /// Pre-roll samples at the start of `live.buf` (mic rate).
    pub pre_roll: usize,
    /// The stream was already open (press inside the linger).
    pub reused: bool,
}

impl Recorder {
    pub fn start(device_name: Option<String>) -> Result<Recorder, String> {
        let mut g = ENGINE.lock().unwrap();
        let mut register = true;
        if let Some(e) = g.as_ref() {
            let usable = e.device == device_name && !e.shared.broken.load(Ordering::SeqCst) && !e.shared.closed.load(Ordering::SeqCst);
            if usable && e.shared.take.lock().unwrap().is_none() {
                let pre: Vec<f32> = {
                    let r = e.shared.ring.lock().unwrap();
                    let n = (e.rate as f64 * PRE_ROLL.as_secs_f64()) as usize;
                    r.iter().skip(r.len().saturating_sub(n)).copied().collect()
                };
                let pre_roll = pre.len();
                let mut v = Vec::with_capacity(e.rate as usize * 10);
                v.extend(pre);
                let buf = Arc::new(Mutex::new(v));
                *e.shared.take.lock().unwrap() = Some(buf.clone());
                let _ = e.ctl.lock().unwrap().send(Ctl::Take);
                return Ok(Recorder { engine: Some(e.clone()), live: Live { buf, rate: e.rate }, pre_roll, reused: true });
            }
            if usable {
                // In use by another take (mic test + dictation): open a second stream beside it.
                register = false;
            } else {
                // Another device or a dead stream: replace it.
                let _ = e.ctl.lock().unwrap().send(Ctl::Close);
                *g = None;
            }
        }
        let shared = Arc::new(Shared { take: Mutex::new(None), ring: Mutex::new(Default::default()), broken: AtomicBool::new(false), closed: AtomicBool::new(false) });
        let buf = Arc::new(Mutex::new(Vec::with_capacity(48_000 * 10)));
        *shared.take.lock().unwrap() = Some(buf.clone());
        let (ctl_tx, ctl_rx) = mpsc::channel::<Ctl>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<u32, String>>();
        let sh = shared.clone();
        let dev = device_name.clone();
        std::thread::Builder::new().name("halo-mic".into()).spawn(move || mic_thread(dev, sh, ctl_rx, ready_tx)).map_err(|e| e.to_string())?;
        match ready_rx.recv() {
            Ok(Ok(rate)) => {
                let e = Arc::new(Engine { device: device_name, rate, ctl: Mutex::new(ctl_tx), shared });
                if register {
                    *g = Some(e.clone());
                }
                Ok(Recorder { engine: Some(e), live: Live { buf, rate }, pre_roll: 0, reused: false })
            }
            Ok(Err(e)) => Err(e),
            Err(_) => Err("Microphone thread stopped unexpectedly".into()),
        }
    }

    /// A recorder with no microphone behind it (HALO_TEST_TRANSCRIPT, CI only).
    pub fn silent() -> Recorder {
        Recorder { engine: None, live: Live { buf: Arc::new(Mutex::new(Vec::new())), rate: TARGET_RATE }, pre_roll: 0, reused: false }
    }

    /// Stop and return all audio at the mic's own rate.
    pub fn stop_native(self) -> Result<(Vec<f32>, u32), String> {
        if let Some(e) = &self.engine {
            *e.shared.take.lock().unwrap() = None;
            let _ = e.ctl.lock().unwrap().send(if linger_on() { Ctl::Release } else { Ctl::Close });
        }
        let samples = std::mem::take(&mut *self.live.buf.lock().unwrap());
        Ok((samples, self.live.rate))
    }

    /// Stop and return all audio at 16 kHz mono.
    pub fn stop(self) -> Result<Vec<f32>, String> {
        let (s, rate) = self.stop_native()?;
        Ok(resample(&s, rate))
    }
}

/// Close a lingering microphone now (e.g. the mic setting changed).
pub fn close_idle() {
    if let Some(e) = ENGINE.lock().unwrap().take() {
        let _ = e.ctl.lock().unwrap().send(Ctl::Close);
    }
}

pub fn list_devices() -> Vec<String> {
    let host = cpal::default_host();
    let mut out = Vec::new();
    if let Ok(devs) = host.input_devices() {
        for d in devs {
            if let Ok(n) = d.name() {
                if !out.contains(&n) {
                    out.push(n);
                }
            }
        }
    }
    out
}

pub fn default_device() -> Option<String> {
    cpal::default_host().default_input_device().and_then(|d| d.name().ok())
}

fn pick_device(host: &cpal::Host, name: Option<&str>) -> Option<cpal::Device> {
    if let Some(want) = name.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()) {
        if let Ok(devs) = host.input_devices() {
            for d in devs {
                if let Ok(n) = d.name() {
                    let n = n.to_lowercase();
                    if n == want || want.contains(&n) || n.contains(&want) {
                        return Some(d);
                    }
                }
            }
        }
    }
    host.default_input_device()
}

fn mic_thread(device_name: Option<String>, shared: Arc<Shared>, ctl: mpsc::Receiver<Ctl>, ready_tx: mpsc::Sender<Result<u32, String>>) {
    let fail = |e: String| {
        let _ = ready_tx.send(Err(e));
    };
    let host = cpal::default_host();
    let device = match pick_device(&host, device_name.as_deref()) {
        Some(d) => d,
        None => return fail("No microphone found".into()),
    };
    let config = match device.default_input_config() {
        Ok(c) => c,
        Err(e) => return fail(format!("Couldn't open the microphone: {e}")),
    };
    let rate = config.sample_rate().0;
    let channels = config.channels() as usize;
    let max_len = rate as usize * MAX_SECONDS;
    let ring_cap = (rate as f64 * 0.5) as usize;
    let sh_err = shared.clone();
    let err_fn = move |e| {
        eprintln!("[halo] mic stream error: {e}");
        sh_err.broken.store(true, Ordering::SeqCst);
    };

    macro_rules! build {
        ($t:ty, $conv:expr) => {{
            let sh = shared.clone();
            let mut mono: Vec<f32> = Vec::with_capacity(4096);
            device.build_input_stream(
                &config.clone().into(),
                move |data: &[$t], _: &cpal::InputCallbackInfo| {
                    mono.clear();
                    for frame in data.chunks(channels.max(1)) {
                        let mut s = 0.0f32;
                        for x in frame {
                            s += $conv(*x);
                        }
                        mono.push(s / frame.len() as f32);
                    }
                    if let Some(b) = sh.take.lock().unwrap().as_ref() {
                        let mut v = b.lock().unwrap();
                        if v.len() < max_len {
                            v.extend_from_slice(&mono);
                        }
                    }
                    let mut r = sh.ring.lock().unwrap();
                    r.extend(mono.iter().copied());
                    let extra = r.len().saturating_sub(ring_cap);
                    r.drain(..extra);
                },
                err_fn.clone(),
                None,
            )
        }};
    }

    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => build!(f32, |x: f32| x),
        cpal::SampleFormat::I16 => build!(i16, |x: i16| x as f32 / 32768.0),
        cpal::SampleFormat::U16 => build!(u16, |x: u16| (x as f32 - 32768.0) / 32768.0),
        cpal::SampleFormat::I32 => build!(i32, |x: i32| x as f32 / 2147483648.0),
        cpal::SampleFormat::U8 => build!(u8, |x: u8| (x as f32 - 128.0) / 128.0),
        other => return fail(format!("Unsupported microphone format {other:?}")),
    };
    let stream = match stream {
        Ok(s) => s,
        Err(e) => return fail(format!("Couldn't start the microphone: {e}")),
    };
    if let Err(e) = stream.play() {
        return fail(format!("Couldn't start the microphone: {e}"));
    }
    let _ = ready_tx.send(Ok(rate));
    // In use until released; then linger, unless a new take comes first.
    let mut deadline: Option<Instant> = None;
    loop {
        let msg = match deadline {
            None => ctl.recv().ok(),
            Some(d) => match ctl.recv_timeout(d.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    // Close, unless a take grabbed the stream in the meantime.
                    let mut g = ENGINE.lock().unwrap();
                    if shared.take.lock().unwrap().is_some() {
                        deadline = None;
                        continue;
                    }
                    shared.closed.store(true, Ordering::SeqCst);
                    if g.as_ref().map(|e| Arc::ptr_eq(&e.shared, &shared)).unwrap_or(false) {
                        *g = None;
                    }
                    break;
                }
                Err(_) => None,
            },
        };
        match msg {
            Some(Ctl::Take) => deadline = None,
            Some(Ctl::Release) => deadline = Some(Instant::now() + LINGER),
            Some(Ctl::Close) | None => {
                shared.closed.store(true, Ordering::SeqCst);
                break;
            }
        }
    }
    drop(stream);
}

/// Resample mono audio to 16 kHz with sherpa-onnx's linear resampler.
pub fn resample(samples: &[f32], rate: u32) -> Vec<f32> {
    if rate == TARGET_RATE || samples.is_empty() {
        return samples.to_vec();
    }
    match sherpa_onnx::LinearResampler::create(rate as i32, TARGET_RATE as i32) {
        Some(r) => r.resample(samples, true),
        None => samples.to_vec(),
    }
}

/// Write 16 kHz mono audio as a 16-bit WAV (for optional history playback).
pub fn write_wav(path: &std::path::Path, samples: &[f32]) -> Result<(), String> {
    let spec = hound::WavSpec { channels: 1, sample_rate: TARGET_RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
    for s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16).map_err(|e| e.to_string())?;
    }
    w.finalize().map_err(|e| e.to_string())
}

pub fn is_silent(samples: &[f32]) -> bool {
    samples.len() < 4_000 || samples.iter().fold(0.0f32, |m, x| m.max(x.abs())) < 0.003
}
