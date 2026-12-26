//! Layer 2: who is talking. 3D-Speaker ERes2Net embeddings through sherpa-onnx,
//! matched against enrolled profiles (cosine, see halo_core::voice).

use sherpa_onnx::{SpeakerEmbeddingExtractor, SpeakerEmbeddingExtractorConfig};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct SpeakerId {
    path: PathBuf,
    ext: Mutex<Option<SpeakerEmbeddingExtractor>>,
}

impl SpeakerId {
    /// `path`: the ERes2Net .onnx file.
    pub fn new(path: &Path) -> Self {
        SpeakerId { path: path.to_path_buf(), ext: Mutex::new(None) }
    }

    pub fn is_loaded(&self) -> bool {
        self.ext.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    pub fn ensure_loaded(&self) -> Result<(), String> {
        let mut g = self.ext.lock().map_err(|_| "speaker lock poisoned")?;
        if g.is_some() {
            return Ok(());
        }
        if !self.path.is_file() {
            return Err("The speaker model isn't downloaded yet".into());
        }
        let cfg = SpeakerEmbeddingExtractorConfig {
            model: Some(self.path.to_string_lossy().into_owned()),
            num_threads: 2,
            debug: false,
            provider: Some("cpu".into()),
        };
        let ext = SpeakerEmbeddingExtractor::create(&cfg).ok_or("Couldn't load the speaker model")?;
        *g = Some(ext);
        Ok(())
    }

    /// Embedding for 16 kHz mono audio (needs about a second of speech).
    pub fn embed(&self, samples: &[f32]) -> Result<Option<Vec<f32>>, String> {
        if samples.len() < 16_000 {
            return Ok(None);
        }
        self.ensure_loaded()?;
        let g = self.ext.lock().map_err(|_| "speaker lock poisoned")?;
        let ext = g.as_ref().ok_or("speaker model not loaded")?;
        let stream = ext.create_stream().ok_or("speaker stream")?;
        stream.accept_waveform(16_000, samples);
        stream.input_finished();
        if !ext.is_ready(&stream) {
            return Ok(None);
        }
        Ok(ext.compute(&stream))
    }

    /// Embedding of one short window (Focus on my voice): any length from
    /// halo_core::focus::MIN_JUDGE (0.6 s) up. None when shorter or not ready.
    pub fn embed_window(&self, samples: &[f32]) -> Option<Vec<f32>> {
        if samples.len() < halo_core::focus::MIN_JUDGE {
            return None;
        }
        self.ensure_loaded().ok()?;
        let g = self.ext.lock().ok()?;
        let ext = g.as_ref()?;
        let stream = ext.create_stream()?;
        stream.accept_waveform(16_000, samples);
        stream.input_finished();
        if !ext.is_ready(&stream) {
            return None;
        }
        ext.compute(&stream)
    }

    /// Non-blocking variant for live identification while recording.
    pub fn try_embed(&self, samples: &[f32]) -> Option<Vec<f32>> {
        if samples.len() < 16_000 {
            return None;
        }
        let g = self.ext.try_lock().ok()?;
        let ext = g.as_ref()?;
        let stream = ext.create_stream()?;
        stream.accept_waveform(16_000, samples);
        stream.input_finished();
        if !ext.is_ready(&stream) {
            return None;
        }
        ext.compute(&stream)
    }
}
