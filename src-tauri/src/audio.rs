//! Microphone capture with cpal. The stream lives on its own thread (cpal
//! streams aren't Send everywhere). Samples are downmixed to mono into a
//! shared buffer so the pipeline can read live partials and the level meter
//! while recording; everything is resampled to 16 kHz for the models.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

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

pub struct Recorder {
    stop_tx: mpsc::Sender<()>,
    handle: JoinHandle<Result<(), String>>,
    pub live: Live,
}

impl Recorder {
    pub fn start(device_name: Option<String>) -> Result<Recorder, String> {
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<Live, String>>();
        let handle = std::thread::Builder::new()
            .name("halo-mic".into())
            .spawn(move || record_thread(device_name, stop_rx, ready_tx))
            .map_err(|e| e.to_string())?;
        match ready_rx.recv() {
            Ok(Ok(live)) => Ok(Recorder { stop_tx, handle, live }),
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(_) => Err("Microphone thread stopped unexpectedly".into()),
        }
    }

    /// A recorder with no microphone behind it (HALO_TEST_TRANSCRIPT, CI only).
    pub fn silent() -> Recorder {
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let handle = std::thread::spawn(move || {
            let _ = stop_rx.recv();
            Ok(())
        });
        Recorder { stop_tx, handle, live: Live { buf: Arc::new(Mutex::new(Vec::new())), rate: TARGET_RATE } }
    }

    /// Stop and return all audio at 16 kHz mono.
    pub fn stop(self) -> Result<Vec<f32>, String> {
        let _ = self.stop_tx.send(());
        self.handle.join().map_err(|_| "Microphone thread crashed".to_string())??;
        let samples = std::mem::take(&mut *self.live.buf.lock().unwrap());
        Ok(resample(&samples, self.live.rate))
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

fn record_thread(device_name: Option<String>, stop_rx: mpsc::Receiver<()>, ready_tx: mpsc::Sender<Result<Live, String>>) -> Result<(), String> {
    let fail = |e: String, tx: &mpsc::Sender<Result<Live, String>>| {
        let _ = tx.send(Err(e.clone()));
        Err(e)
    };
    let host = cpal::default_host();
    let device = match pick_device(&host, device_name.as_deref()) {
        Some(d) => d,
        None => return fail("No microphone found".into(), &ready_tx),
    };
    let config = match device.default_input_config() {
        Ok(c) => c,
        Err(e) => return fail(format!("Couldn't open the microphone: {e}"), &ready_tx),
    };
    let rate = config.sample_rate().0;
    let channels = config.channels() as usize;
    let max_len = rate as usize * MAX_SECONDS;
    let buf: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::with_capacity(rate as usize * 10)));
    let err_fn = |e| eprintln!("[halo] mic stream error: {e}");

    macro_rules! build {
        ($t:ty, $conv:expr) => {{
            let b = buf.clone();
            device.build_input_stream(
                &config.clone().into(),
                move |data: &[$t], _: &cpal::InputCallbackInfo| {
                    let mut v = b.lock().unwrap();
                    if v.len() >= max_len {
                        return;
                    }
                    for frame in data.chunks(channels.max(1)) {
                        let mut s = 0.0f32;
                        for x in frame {
                            s += $conv(*x);
                        }
                        v.push(s / frame.len() as f32);
                    }
                },
                err_fn,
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
        other => return fail(format!("Unsupported microphone format {other:?}"), &ready_tx),
    };
    let stream = match stream {
        Ok(s) => s,
        Err(e) => return fail(format!("Couldn't start the microphone: {e}"), &ready_tx),
    };
    if let Err(e) = stream.play() {
        return fail(format!("Couldn't start the microphone: {e}"), &ready_tx);
    }
    let _ = ready_tx.send(Ok(Live { buf: buf.clone(), rate }));
    let _ = stop_rx.recv();
    drop(stream);
    Ok(())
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
