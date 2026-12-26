//! User settings, stored as JSON in the app data folder.

use halo_core::text::SearchMode;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Layers {
    pub speaker: bool,
    pub cleanup: bool,
    pub grammar: bool,
    pub smart_insert: bool,
}

impl Default for Layers {
    fn default() -> Self {
        Layers { speaker: true, cleanup: true, grammar: true, smart_insert: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub hotkey_vk: u32,
    pub hotkey_mods: u8,
    /// "hold" (hold to talk; a quick tap latches hands-free) or "toggle" (tap to start, tap to stop).
    pub mode: String,
    pub mic: Option<String>,
    pub typing_wpm: f64,
    /// "casual" | "formal" | "verbatim"
    pub default_style: String,
    /// app_key -> style
    pub app_styles: BTreeMap<String, String>,
    pub search_mode: SearchMode,
    /// "bottom" | "top" | "left" | "right"
    pub pill_edge: String,
    /// Position along the edge, 0..1.
    pub pill_pos: f64,
    pub pill_idle: bool,
    pub pill_locked: bool,
    /// "dark" | "light" | "system"
    pub theme: String,
    /// "aurora" | "ocean" | "ember" | "mono"
    pub accent: String,
    pub reduce_motion: bool,
    /// Days of history to keep; 0 keeps everything.
    pub history_days: u32,
    pub keep_audio: bool,
    pub audio_days: u32,
    pub autostart: bool,
    pub restore_clipboard: bool,
    pub layers: Layers,
    /// "0.5b" | "1.5b" | "3b"
    pub llm_size: String,
    /// Speed / Balanced / Quality (v0.1.9): "auto" | "speed" | "balanced" | "quality".
    /// Auto picks from the hardware check at launch (halo_engine::hw).
    pub speed: String,
    /// Last hardware check's tier ("" | "low" | "mid" | "high") and the
    /// hardware it was measured on (hw::Hw::sig), so the next launch starts
    /// with it (and a weak machine never loads the cleanup model at all).
    pub hw_tier: String,
    pub hw_sig: String,
    pub auto_speaker: bool,
    /// "Focus on my voice" (v0.2.0): "auto" (on when a voice is enrolled) | "on" | "off".
    pub focus_voice: String,
    /// "relaxed" | "normal" | "strict".
    pub focus_level: String,
    /// Seconds of other voices left out so far (Speakers page line).
    pub focus_dropped_secs: f64,
    pub onboarded: bool,
    pub user_name: String,
    pub paused: bool,
    /// Linux "Compatibility pill": "auto" | "compat" ("xwayland" from v0.1.1
    /// means the same). X11: a solid pill that needs no transparency (applies
    /// at once). Wayland: also shows the pill through XWayland (next start).
    pub linux_pill_mode: String,
    /// Uplink: check for updates at launch and every few hours (never installs on its own).
    pub uplink_auto: bool,
    /// Uplink: the version whose notice the user put off with "Later".
    pub uplink_skip: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            hotkey_vk: halo_win::keys::VK_RMENU,
            hotkey_mods: 0,
            mode: "hold".into(),
            mic: None,
            typing_wpm: 40.0,
            default_style: "casual".into(),
            app_styles: [
                ("google-docs", "formal"),
                ("winword", "formal"),
                ("word-web", "formal"),
                ("outlook", "formal"),
                ("gmail", "formal"),
                ("discord", "casual"),
                ("slack", "casual"),
                ("whatsapp", "casual"),
            ]
            .into_iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
            search_mode: SearchMode::Strip,
            pill_edge: "bottom".into(),
            pill_pos: 0.5,
            pill_idle: true,
            pill_locked: false,
            theme: "dark".into(),
            accent: "aurora".into(),
            reduce_motion: false,
            history_days: 0,
            keep_audio: false,
            audio_days: 7,
            autostart: false,
            restore_clipboard: true,
            layers: Layers::default(),
            llm_size: "1.5b".into(),
            speed: "auto".into(),
            hw_tier: String::new(),
            hw_sig: String::new(),
            auto_speaker: true,
            focus_voice: "auto".into(),
            focus_level: "normal".into(),
            focus_dropped_secs: 0.0,
            onboarded: false,
            user_name: String::new(),
            paused: false,
            linux_pill_mode: "auto".into(),
            uplink_auto: true,
            uplink_skip: String::new(),
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Settings {
        match std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok()) {
            Some(s) => s,
            None => {
                // First run: a weak computer starts on the light cleanup model
                // (smaller download; used if the user picks Balanced or Quality).
                let mut s = Settings::default();
                if halo_engine::hw::detect().static_tier() == halo_engine::hw::Tier::Low {
                    s.llm_size = "0.5b".into();
                }
                s
            }
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    /// Merge a partial JSON object into the settings.
    pub fn patch(&self, patch: &serde_json::Value) -> Result<Settings, String> {
        let mut cur = serde_json::to_value(self).map_err(|e| e.to_string())?;
        merge(&mut cur, patch);
        serde_json::from_value(cur).map_err(|e| format!("Bad setting: {e}"))
    }

    pub fn hotkey_label(&self) -> String {
        halo_win::keys::label(self.hotkey_vk, self.hotkey_mods)
    }
}

fn merge(a: &mut serde_json::Value, b: &serde_json::Value) {
    match (a, b) {
        (serde_json::Value::Object(a), serde_json::Value::Object(b)) => {
            for (k, v) in b {
                if v.is_object() && a.get(k).map(|x| x.is_object()).unwrap_or(false) && k != "app_styles" {
                    merge(a.get_mut(k).unwrap(), v);
                } else {
                    a.insert(k.clone(), v.clone());
                }
            }
        }
        (a, b) => *a = b.clone(),
    }
}
