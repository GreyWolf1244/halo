//! Model downloads: resumable (HTTP Range), verified (pinned SHA-256), stored
//! in the app data dir. Nothing is bundled in the installer.

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// A .tar.bz2 whose single top-level folder is extracted into `dest`.
    TarBz2,
    /// A single file saved as `dest`.
    File,
}

pub struct Spec {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
    pub kind: Kind,
    pub dest: &'static str,
}

pub const STT: Spec = Spec {
    id: "stt",
    name: "Parakeet TDT 0.6B v2",
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8.tar.bz2",
    sha256: "6fc4426b54aa549a0019b8a75b8dea59164e71790a37ac56a045ad57f915f714",
    size: 482_440_461,
    kind: Kind::TarBz2,
    dest: "parakeet-tdt-0.6b-v2-int8",
};

pub const SPEAKER: Spec = Spec {
    id: "speaker",
    name: "3D-Speaker ERes2Net (VoxCeleb)",
    url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_eres2net_sv_en_voxceleb_16k.onnx",
    sha256: "c4947caf150b8502fdd75bbe4089b971ab1ec42e90ee3ba547faca2cde44d9ee",
    size: 26_485_264,
    kind: Kind::File,
    dest: "3dspeaker_speech_eres2net_sv_en_voxceleb_16k.onnx",
};

pub const LLM_SMALL: Spec = Spec {
    id: "llm-0.5b",
    name: "Qwen 2.5 0.5B Instruct",
    url: "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/main/qwen2.5-0.5b-instruct-q4_k_m.gguf",
    sha256: "74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db",
    size: 491_400_032,
    kind: Kind::File,
    dest: "qwen2.5-0.5b-instruct-q4_k_m.gguf",
};

pub const LLM_MEDIUM: Spec = Spec {
    id: "llm-1.5b",
    name: "Qwen 2.5 1.5B Instruct",
    url: "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf",
    sha256: "6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e",
    size: 1_117_320_736,
    kind: Kind::File,
    dest: "qwen2.5-1.5b-instruct-q4_k_m.gguf",
};

pub const LLM_LARGE: Spec = Spec {
    id: "llm-3b",
    name: "Qwen 2.5 3B Instruct",
    url: "https://huggingface.co/Qwen/Qwen2.5-3B-Instruct-GGUF/resolve/main/qwen2.5-3b-instruct-q4_k_m.gguf",
    sha256: "626b4a6678b86442240e33df819e00132d3ba7dddfe1cdc4fbb18e0a9615c62d",
    size: 2_104_932_768,
    kind: Kind::File,
    dest: "qwen2.5-3b-instruct-q4_k_m.gguf",
};

pub const ALL: [&Spec; 5] = [&STT, &SPEAKER, &LLM_SMALL, &LLM_MEDIUM, &LLM_LARGE];

pub const STT_FILES: [&str; 4] = ["encoder.int8.onnx", "decoder.int8.onnx", "joiner.int8.onnx", "tokens.txt"];

pub fn by_id(id: &str) -> Option<&'static Spec> {
    ALL.iter().copied().find(|s| s.id == id)
}

/// The cleanup model for a size setting ("0.5b" | "1.5b" | "3b").
pub fn llm_for(size: &str) -> &'static Spec {
    match size {
        "0.5b" => &LLM_SMALL,
        "3b" => &LLM_LARGE,
        _ => &LLM_MEDIUM,
    }
}

pub fn dest_path(dir: &Path, spec: &Spec) -> PathBuf {
    dir.join(spec.dest)
}

pub fn is_ready(dir: &Path, spec: &Spec) -> bool {
    let p = dest_path(dir, spec);
    match spec.kind {
        Kind::File => fs::metadata(&p).map(|m| m.len() == spec.size).unwrap_or(false),
        Kind::TarBz2 => STT_FILES.iter().all(|f| p.join(f).is_file()),
    }
}

pub fn disk_bytes(dir: &Path, spec: &Spec) -> u64 {
    let p = dest_path(dir, spec);
    match spec.kind {
        Kind::File => fs::metadata(&p).map(|m| m.len()).unwrap_or(0),
        Kind::TarBz2 => STT_FILES.iter().map(|f| fs::metadata(p.join(f)).map(|m| m.len()).unwrap_or(0)).sum(),
    }
}

fn part_path(dir: &Path, spec: &Spec) -> PathBuf {
    let name = spec.url.rsplit('/').next().unwrap_or(spec.dest);
    dir.join(format!("{name}.part"))
}

pub fn partial_bytes(dir: &Path, spec: &Spec) -> u64 {
    fs::metadata(part_path(dir, spec)).map(|m| m.len()).unwrap_or(0)
}

pub fn delete(dir: &Path, spec: &Spec) {
    let p = dest_path(dir, spec);
    let _ = fs::remove_file(&p);
    let _ = fs::remove_dir_all(&p);
    let _ = fs::remove_file(part_path(dir, spec));
}

#[derive(Clone, Serialize)]
pub struct Progress {
    pub id: &'static str,
    /// "download" | "verify" | "extract" | "done" | "error" | "paused"
    pub phase: &'static str,
    pub done: u64,
    pub total: u64,
    /// Bytes per second over the last update.
    pub rate: f64,
    pub message: Option<String>,
}

fn emit(app: &AppHandle, p: Progress) {
    let _ = app.emit("halo://model-progress", p);
}

pub fn client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .user_agent("Halo/0.1 (model downloader)")
        .connect_timeout(Duration::from_secs(20))
        .timeout(None)
        .build()
        .map_err(|e| e.to_string())
}

/// Download one model if it's missing.
pub fn fetch(app: &AppHandle, dir: &Path, spec: &'static Spec, cancel: &AtomicBool) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("Couldn't create the models folder: {e}"))?;
    if is_ready(dir, spec) {
        emit(app, Progress { id: spec.id, phase: "done", done: spec.size, total: spec.size, rate: 0.0, message: None });
        return Ok(());
    }
    let client = client()?;
    match fetch_one(app, &client, dir, spec, cancel) {
        Ok(()) => {
            emit(app, Progress { id: spec.id, phase: "done", done: spec.size, total: spec.size, rate: 0.0, message: None });
            Ok(())
        }
        Err(e) => {
            let done = partial_bytes(dir, spec);
            if cancel.load(Ordering::SeqCst) {
                emit(app, Progress { id: spec.id, phase: "paused", done, total: spec.size, rate: 0.0, message: None });
            } else {
                emit(app, Progress { id: spec.id, phase: "error", done, total: spec.size, rate: 0.0, message: Some(e.clone()) });
            }
            Err(e)
        }
    }
}

fn fetch_one(app: &AppHandle, client: &reqwest::blocking::Client, dir: &Path, spec: &'static Spec, cancel: &AtomicBool) -> Result<(), String> {
    let part = part_path(dir, spec);
    let mut have = partial_bytes(dir, spec);
    if have > spec.size {
        let _ = fs::remove_file(&part);
        have = 0;
    }
    let mut attempts = 0;
    while have < spec.size {
        if cancel.load(Ordering::SeqCst) {
            return Err("Paused".into());
        }
        if let Err(e) = download_range(app, client, spec, &part, have, cancel) {
            if cancel.load(Ordering::SeqCst) {
                return Err("Paused".into());
            }
            attempts += 1;
            if attempts >= 5 {
                return Err(format!("Download failed: {e}"));
            }
            std::thread::sleep(Duration::from_secs(2 * attempts));
        }
        have = partial_bytes(dir, spec);
    }

    emit(app, Progress { id: spec.id, phase: "verify", done: 0, total: spec.size, rate: 0.0, message: None });
    let digest = sha256_file(&part, |done| {
        emit(app, Progress { id: spec.id, phase: "verify", done, total: spec.size, rate: 0.0, message: None });
    })
    .map_err(|e| format!("Couldn't read the download: {e}"))?;
    if !digest.eq_ignore_ascii_case(spec.sha256) {
        let _ = fs::remove_file(&part);
        return Err("The download was corrupted, so it was discarded. Try again.".into());
    }

    let dest = dest_path(dir, spec);
    match spec.kind {
        Kind::File => {
            let _ = fs::remove_file(&dest);
            fs::rename(&part, &dest).map_err(|e| e.to_string())?;
        }
        Kind::TarBz2 => {
            emit(app, Progress { id: spec.id, phase: "extract", done: 0, total: spec.size, rate: 0.0, message: None });
            let tmp = dir.join(format!("{}.extracting", spec.dest));
            let _ = fs::remove_dir_all(&tmp);
            extract_tar_bz2(&part, &tmp).map_err(|e| format!("Couldn't unpack the model: {e}"))?;
            let _ = fs::remove_dir_all(&dest);
            fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
            let _ = fs::remove_file(&part);
        }
    }
    if !is_ready(dir, spec) {
        return Err("The model files are incomplete after unpacking.".into());
    }
    Ok(())
}

fn download_range(app: &AppHandle, client: &reqwest::blocking::Client, spec: &'static Spec, part: &Path, have: u64, cancel: &AtomicBool) -> Result<(), String> {
    let mut req = client.get(spec.url);
    if have > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={have}-"));
    }
    let mut resp = req.send().map_err(|e| e.to_string())?;
    let status = resp.status();
    let mut file = if have > 0 && status.as_u16() == 206 {
        OpenOptions::new().append(true).open(part).map_err(|e| e.to_string())?
    } else if status.is_success() {
        File::create(part).map_err(|e| e.to_string())?
    } else if status.as_u16() == 416 {
        return Ok(());
    } else {
        return Err(format!("Server answered {status}"));
    };
    let mut done = if status.as_u16() == 206 { have } else { 0 };
    let mut buf = vec![0u8; 256 * 1024];
    let mut last = Instant::now();
    let mut last_done = done;
    loop {
        if cancel.load(Ordering::SeqCst) {
            file.flush().ok();
            return Err("Paused".into());
        }
        let n = resp.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done += n as u64;
        let el = last.elapsed();
        if el >= Duration::from_millis(250) {
            let rate = (done - last_done) as f64 / el.as_secs_f64();
            last = Instant::now();
            last_done = done;
            emit(app, Progress { id: spec.id, phase: "download", done, total: spec.size, rate, message: None });
        }
    }
    file.flush().map_err(|e| e.to_string())?;
    Ok(())
}

fn sha256_file(path: &Path, mut on_progress: impl FnMut(u64)) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut done = 0u64;
    let mut last = Instant::now();
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        done += n as u64;
        if last.elapsed() >= Duration::from_millis(200) {
            last = Instant::now();
            on_progress(done);
        }
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn extract_tar_bz2(archive: &Path, out: &Path) -> std::io::Result<()> {
    fs::create_dir_all(out)?;
    let f = File::open(archive)?;
    let mut ar = tar::Archive::new(bzip2::read::BzDecoder::new(std::io::BufReader::new(f)));
    for entry in ar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let mut comps = path.components();
        comps.next();
        let rel: PathBuf = comps.collect();
        if rel.as_os_str().is_empty() {
            continue;
        }
        let rel_s = rel.to_string_lossy();
        if rel_s.starts_with("test_wavs") || rel_s.ends_with(".md") {
            continue;
        }
        if rel.components().count() != 1 || !entry.header().entry_type().is_file() {
            continue;
        }
        let mut w = File::create(out.join(&rel))?;
        std::io::copy(&mut entry, &mut w)?;
    }
    Ok(())
}
