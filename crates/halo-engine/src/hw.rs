//! What kind of computer Halo is running on (v0.1.9), so a weak machine gets
//! a fast default instead of a pipeline sized for a desktop.
//!
//! The check is cheap: CPU counts, total memory, and the timings the launch
//! warm-up already takes (speech model real-time factor, LLM speed). No
//! terminal, no benchmark run the user has to wait for.
//!
//! HALO_CORES=N pretends the machine has N cores (CI uses it with `taskset`
//! to simulate a weak laptop on a bigger runner).

use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// Few cores or little memory: rule-based cleanup by default, speaker ID
    /// only from the live chip, lighter live preview.
    Low,
    /// Typical laptop: the LLM runs when needed, inside a ~1 s budget.
    Mid,
    /// Plenty of CPU: the LLM runs whenever the text needs it.
    High,
}

impl Tier {
    pub fn as_str(&self) -> &'static str {
        match self {
            Tier::Low => "low",
            Tier::Mid => "mid",
            Tier::High => "high",
        }
    }

    pub fn parse(s: &str) -> Option<Tier> {
        match s {
            "low" => Some(Tier::Low),
            "mid" => Some(Tier::Mid),
            "high" => Some(Tier::High),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct Hw {
    pub logical: usize,
    pub physical: usize,
    /// Total memory in MB (0 when unknown).
    pub ram_mb: u64,
    /// HALO_CORES override in effect.
    pub simulated: bool,
}

/// HALO_RAM_MB=N pretends the machine has N MB of memory (CI's weak-machine
/// job runs under a memory cap that /proc/meminfo doesn't show).
fn env_ram_mb() -> Option<u64> {
    std::env::var("HALO_RAM_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|n| *n > 0)
}

fn env_cores() -> Option<usize> {
    std::env::var("HALO_CORES").ok().and_then(|v| v.trim().parse::<usize>().ok()).filter(|n| *n > 0)
}

pub fn detect() -> Hw {
    static H: OnceLock<Hw> = OnceLock::new();
    *H.get_or_init(|| {
        let ram_mb = env_ram_mb().unwrap_or_else(total_ram_mb);
        match env_cores() {
            Some(n) => Hw { logical: n, physical: n, ram_mb, simulated: true },
            None => {
                let logical = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
                let physical = num_cpus::get_physical().clamp(1, logical.max(1));
                Hw { logical, physical, ram_mb, simulated: false }
            }
        }
    })
}

impl Hw {
    /// Identifies this hardware for the saved tier: a tier saved on another
    /// computer (or before a RAM upgrade) is not reused.
    pub fn sig(&self) -> String {
        format!("{}c{}p{}g", self.logical, self.physical, (self.ram_mb + 512) / 1024)
    }

    /// The tier to start with at launch: the one saved by the last run's
    /// hardware check on this same hardware, else from cores and memory.
    pub fn launch_tier(&self, saved_tier: &str, saved_sig: &str) -> Tier {
        match Tier::parse(saved_tier) {
            Some(t) if saved_sig == self.sig() => t,
            _ => self.static_tier(),
        }
    }

    /// Tier from the hardware alone (before any timing is known).
    pub fn static_tier(&self) -> Tier {
        if self.logical <= 2 || self.physical <= 1 || (self.ram_mb > 0 && self.ram_mb < 6_000) {
            Tier::Low
        } else if self.physical <= 2 || self.logical <= 4 || (self.ram_mb > 0 && self.ram_mb < 12_000) {
            Tier::Mid
        } else {
            Tier::High
        }
    }

    /// Too few cores to run speech and speaker models side by side without
    /// slowing the speech model down (they'd share the same cores).
    pub fn low_core(&self) -> bool {
        self.physical <= 2 && self.logical <= 2
    }

    /// Tier with timings: `stt_rtf` is speech-model seconds per second of
    /// audio (real dictations; the warm-up decode scaled down as a first
    /// guess), `llm_prompt_ms` the cleanup model's prompt cost per token at
    /// warm-up. Thresholds from the CI runners (v0.1.9): a 2-core runner
    /// measured RTF ~0.36 and ~26 ms/token, a 4-thread one ~0.28 and ~17.
    pub fn tier(&self, stt_rtf: Option<f64>, llm_prompt_ms: Option<f64>) -> Tier {
        let mut t = self.static_tier();
        if stt_rtf.map(|r| r > 0.4).unwrap_or(false) || llm_prompt_ms.map(|m| m > 24.0).unwrap_or(false) {
            t = Tier::Low;
        } else if t == Tier::High && (stt_rtf.map(|r| r > 0.15).unwrap_or(false) || llm_prompt_ms.map(|m| m > 12.0).unwrap_or(false)) {
            t = Tier::Mid;
        }
        t
    }
}

/// The speech model's speed for `Hw::tier`: real dictations once there are
/// some, else half the warm-up decode's (a first run is about twice as slow).
pub fn stt_rtf(stt: &crate::stt::Stt) -> Option<f64> {
    stt.recent_rtf().or(stt.warm_rtf().map(|r| r * 0.5))
}

/// Generation threads for the cleanup model: physical cores (at least 2 when
/// there are 2 CPUs), at most 8. Every logical CPU was ~10 % faster for the
/// cleanup alone, but the model also loads and prefetches while the speech
/// model works, and on a 2-core/4-thread runner that contention made the
/// first press after launch ~0.7 s slower (bench run 51864749000).
pub fn llm_threads() -> i32 {
    let h = detect();
    h.physical.max(2.min(h.logical)).clamp(1, 8) as i32
}

/// Speech-model threads: physical cores, at most 4.
pub fn stt_threads() -> i32 {
    detect().physical.clamp(1, 4) as i32
}


/// The Speed / Balanced / Quality choice (Settings > Models; "auto" picks by tier).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Rule-based cleanup only (fillers, stutters, punctuation, capitals):
    /// the text goes in as soon as the speech model is done.
    Speed,
    /// The cleanup model runs when the text needs it, but never holds the
    /// text back for more than LLM_BUDGET: if it would take longer (or does),
    /// the rule-based text goes in right away.
    Balanced,
    /// v0.1.7 behaviour: the cleanup model runs whenever the text needs it.
    Quality,
}

/// How long Balanced lets the cleanup model hold the text after release.
pub const LLM_BUDGET_MS: u64 = 1000;

impl Mode {
    /// `setting`: "auto" | "speed" | "balanced" | "quality".
    pub fn resolve(setting: &str, tier: Tier) -> Mode {
        match setting {
            "speed" => Mode::Speed,
            "balanced" => Mode::Balanced,
            "quality" => Mode::Quality,
            _ => match tier {
                Tier::Low => Mode::Speed,
                Tier::Mid => Mode::Balanced,
                Tier::High => Mode::Quality,
            },
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::Speed => "speed",
            Mode::Balanced => "balanced",
            Mode::Quality => "quality",
        }
    }

    pub fn llm(&self) -> bool {
        *self != Mode::Speed
    }

    /// Wall-clock budget for the cleanup model after release (None: wait for it).
    pub fn llm_budget_ms(&self) -> Option<u64> {
        match self {
            Mode::Balanced => Some(LLM_BUDGET_MS),
            _ => None,
        }
    }
}

/// v0.2.2: the whole wait after release that Balanced aims to stay under
/// (key release -> text in the field), and what the insert step is given of it.
pub const TARGET_WAIT_MS: u64 = 1500;
pub const INSERT_RESERVE_MS: u64 = 250;

/// How long the release may wait for LLM cleanup, `since_release` after the
/// key came up (None: wait for it, Quality). v0.2.2: Balanced gets what is
/// left of TARGET_WAIT_MS after the insert's share, at most its usual 1 s;
/// with nothing left the rule-based text goes in at once.
pub fn cleanup_budget(mode: Mode, since_release: std::time::Duration) -> Option<std::time::Duration> {
    let b = mode.llm_budget_ms()?;
    let left = TARGET_WAIT_MS.saturating_sub(INSERT_RESERVE_MS).saturating_sub(since_release.as_millis() as u64);
    Some(std::time::Duration::from_millis(b.min(left)))
}

/// v0.2.2: the speech model hears a take in chunks of at least this many
/// seconds, cut in the middle of pauses, and transcribes each chunk while
/// the key is still held, so a long dictation released mid-flow only has its
/// last chunk left (see tachys::Tachys::new). Shorter chunks leave less for
/// the release but give the model less context, so slower machines cut
/// shorter. HALO_CHUNK_SECS overrides it (0 = never cut, v0.2.1 behaviour).
pub fn chunk_secs(tier: Tier) -> f32 {
    if let Some(v) = std::env::var("HALO_CHUNK_SECS").ok().and_then(|v| v.parse::<f32>().ok()) {
        return v.max(0.0);
    }
    match tier {
        Tier::Low => CHUNK_LOW,
        Tier::Mid => CHUNK_MID,
        Tier::High => CHUNK_HIGH,
    }
}
pub const CHUNK_LOW: f32 = 4.0;
pub const CHUNK_MID: f32 = 5.0;
pub const CHUNK_HIGH: f32 = 6.0;

/// Live preview while the key is held: (seconds of audio decoded, pause between
/// decodes in ms). On a weak machine a long preview decode could still be
/// running when the key is released, and the release would wait for it.
pub fn partials(tier: Tier) -> (f32, u64) {
    match tier {
        // v0.2.2: 3 s every 2 s (was 4 s every 1.4 s): the speech model is
        // shared with the chunks done while the key is held, and a preview
        // decode still running at release delays the text.
        Tier::Low => (3.0, 2000),
        _ => (12.0, 650),
    }
}

#[cfg(target_os = "linux")]
fn total_ram_mb() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("MemTotal:")).and_then(|l| l.split_whitespace().nth(1)).and_then(|kb| kb.parse::<u64>().ok()))
        .map(|kb| kb / 1024)
        .unwrap_or(0)
}

#[cfg(windows)]
fn total_ram_mb() -> u64 {
    #[repr(C)]
    struct MemStatusEx {
        len: u32,
        load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page: u64,
        avail_page: u64,
        total_virt: u64,
        avail_virt: u64,
        avail_ext: u64,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(m: *mut MemStatusEx) -> i32;
    }
    let mut m = MemStatusEx { len: std::mem::size_of::<MemStatusEx>() as u32, load: 0, total_phys: 0, avail_phys: 0, total_page: 0, avail_page: 0, total_virt: 0, avail_virt: 0, avail_ext: 0 };
    if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 {
        m.total_phys / (1024 * 1024)
    } else {
        0
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn total_ram_mb() -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tiers() {
        let weak = Hw { logical: 2, physical: 2, ram_mb: 4_000, simulated: false };
        assert_eq!(weak.static_tier(), Tier::Low);
        assert!(weak.low_core());
        let mid = Hw { logical: 4, physical: 2, ram_mb: 16_000, simulated: false };
        assert_eq!(mid.static_tier(), Tier::Mid);
        assert_eq!(mid.tier(Some(0.5), None), Tier::Low);
        let big = Hw { logical: 16, physical: 8, ram_mb: 32_000, simulated: false };
        assert_eq!(big.static_tier(), Tier::High);
        assert_eq!(big.tier(Some(0.05), Some(8.0)), Tier::High);
        // Saved tier: reused on the same hardware only.
        assert_eq!(mid.launch_tier("low", &mid.sig()), Tier::Low);
        assert_eq!(mid.launch_tier("low", &big.sig()), Tier::Mid);
        assert_eq!(mid.launch_tier("", ""), Tier::Mid);
        for t in [Tier::Low, Tier::Mid, Tier::High] {
            assert_eq!(Tier::parse(t.as_str()), Some(t));
        }
    }
}
