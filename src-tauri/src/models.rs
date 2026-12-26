//! Model downloads: resumable (HTTP Range), stall-proof, verified (pinned
//! SHA-256), stored in the app data dir. Nothing is bundled in the installer.
//! The download engine is crates/halo-dl (tested against a stalling server);
//! this file holds the model list and reports progress to the UI.

use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter};

pub use halo_dl::Kind;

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
    // Re-uploaded upstream on 2026-12-25 (encoder weights now in a separate
    // encoder.int8.weights file); v0.2.0's old pin made its download loop forever.
    sha256: "32138e576b4f074155bb3c51f3a7c242c741948b5fce2c6e670cfbf43ccd4775",
    size: 482_423_982,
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

/// The encoder keeps its weights in encoder.int8.weights since the
/// 2026-12-25 re-upload; copies from before that have them inside the .onnx
/// (about 650 MB) and stay valid, so nobody has to download again.
const ENCODER_WEIGHTS: &str = "encoder.int8.weights";

pub fn is_ready(dir: &Path, spec: &Spec) -> bool {
    let p = dest_path(dir, spec);
    match spec.kind {
        Kind::File => fs::metadata(&p).map(|m| m.len() == spec.size).unwrap_or(false),
        Kind::TarBz2 => {
            STT_FILES.iter().all(|f| p.join(f).is_file())
                && (p.join(ENCODER_WEIGHTS).is_file() || fs::metadata(p.join(STT_FILES[0])).map(|m| m.len() > 200_000_000).unwrap_or(false))
        }
    }
}

pub fn disk_bytes(dir: &Path, spec: &Spec) -> u64 {
    let p = dest_path(dir, spec);
    match spec.kind {
        Kind::File => fs::metadata(&p).map(|m| m.len()).unwrap_or(0),
        Kind::TarBz2 => fs::read_dir(&p).map(|it| it.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()).unwrap_or(0),
    }
}

fn part_path(dir: &Path, spec: &Spec) -> PathBuf {
    halo_dl::part_path(&dest_path(dir, spec), spec.url)
}

pub fn partial_bytes(dir: &Path, spec: &Spec) -> u64 {
    fs::metadata(part_path(dir, spec)).map(|m| m.len()).unwrap_or(0)
}

pub fn delete(dir: &Path, spec: &Spec) {
    let p = dest_path(dir, spec);
    let _ = halo_dl::remove_file_retry(&p);
    let _ = halo_dl::remove_dir_retry(&halo_dl::extracting_path(&p));
    let _ = halo_dl::remove_file_retry(&part_path(dir, spec));
}

#[derive(Clone, Serialize)]
pub struct Progress {
    pub id: &'static str,
    /// "download" | "verify" | "extract" | "done" | "error" | "paused"
    pub phase: &'static str,
    /// Bytes downloaded / hashed / unpacked (compressed bytes read) so far.
    pub done: u64,
    pub total: u64,
    /// Bytes per second over the last update (download only).
    pub rate: f64,
    pub message: Option<String>,
}

fn emit(app: &AppHandle, p: Progress) {
    let _ = app.emit("halo://model-progress", p);
}

fn job<'a>(dest: &'a Path, spec: &'static Spec) -> halo_dl::Job<'a> {
    halo_dl::Job { url: spec.url, sha256: spec.sha256, size: spec.size, kind: spec.kind, dest, need: &STT_FILES }
}

/// Download one model if it's missing. Always ends with a "done", "paused"
/// or "error" event, so the UI never waits forever.
pub fn fetch(app: &AppHandle, dir: &Path, spec: &'static Spec, cancel: &AtomicBool) -> Result<(), String> {
    let dest = dest_path(dir, spec);
    if !is_ready(dir, spec) {
        // A folder that isn't complete (say, the encoder's weights file went
        // missing) must not count as done inside halo-dl either.
        let _ = halo_dl::remove_dir_retry(&dest);
    }
    let opts = halo_dl::Opts { user_agent: format!("Halo/{} (model downloader)", env!("CARGO_PKG_VERSION")), ..Default::default() };
    let r = halo_dl::fetch(&job(&dest, spec), cancel, &opts, &mut |t| {
        emit(app, Progress { id: spec.id, phase: t.phase.as_str(), done: t.done, total: t.total, rate: t.rate, message: None });
    });
    match r {
        Ok(()) => {
            emit(app, Progress { id: spec.id, phase: "done", done: spec.size, total: spec.size, rate: 0.0, message: None });
            Ok(())
        }
        Err(e) => {
            let done = partial_bytes(dir, spec);
            if cancel.load(Ordering::SeqCst) || e == halo_dl::PAUSED {
                emit(app, Progress { id: spec.id, phase: "paused", done, total: spec.size, rate: 0.0, message: None });
            } else {
                eprintln!("[halo] model {} download failed: {e}", spec.id);
                emit(app, Progress { id: spec.id, phase: "error", done, total: spec.size, rate: 0.0, message: Some(e.clone()) });
            }
            Err(e)
        }
    }
}
