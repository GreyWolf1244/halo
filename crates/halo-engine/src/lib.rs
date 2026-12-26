//! Halo's speech engine, shared by the app (src-tauri) and the `halo-bench`
//! timing probe so CI measures the exact code the app runs.

pub mod audio;
pub mod core;
pub mod focus;
pub mod hw;
pub mod llm;
pub mod speaker;
pub mod stt;
pub mod tachys;
pub mod vad;

/// Physical CPU cores (hyper-threads not counted).
/// (HALO_CORES overrides it, for weak-machine simulation.)
pub fn physical_cores() -> usize {
    hw::detect().physical
}
