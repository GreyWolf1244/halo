//! "Focus on my voice" (v0.2.0): keep the main speaker's words and drop other
//! voices nearby, so a bystander's words are never typed.
//!
//! The take is split into speech segments by the voice detector, long
//! segments into windows of about 1.25 s. Each window gets a speaker
//! embedding (3D-Speaker ERes2Net) that is compared with the enrolled
//! profiles; the speech model still hears the whole take, and the words whose
//! token timestamps fall in a rejected window are masked out of the
//! transcript (masking kept accuracy better than cutting the audio before the
//! speech model: see BENCHMARKS.md).
//!
//! Pure functions only (no models): the engine embeds, this decides.
//! Thresholds were calibrated on LibriSpeech test-clean mixtures (target
//! windows >= 0.6 s scored >= 0.48 against the enrolled profile in 95 % of
//! cases, other speakers <= 0.29).

use crate::voice::{cosine, normalize, ADAPT};
use serde::{Deserialize, Serialize};

pub const RATE: usize = 16_000;
/// Window length inside a long segment; the last window of a segment takes
/// the remainder (so it is 1.25-2.5 s, or the whole segment when shorter).
pub const WIN: usize = 20_000;
/// Windows shorter than this are never judged on their own embedding (a
/// short "yes" or "okay" scores too unreliably): they follow their neighbours.
pub const MIN_JUDGE: usize = 9_600;
/// A short window is dropped only when the judged windows on both sides, each
/// within this distance, were dropped.
pub const NEIGHBOUR: usize = 16_000;
/// No profile (or none matched): greedy clustering of windows at this cosine,
/// then windows at least this close to the dominant cluster are kept.
pub const CLUSTER: f32 = 0.30;
pub const DOMINANT_KEEP: f32 = 0.25;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Sensitivity {
    Relaxed,
    #[default]
    Normal,
    Strict,
}

impl Sensitivity {
    pub fn parse(s: &str) -> Self {
        match s {
            "relaxed" => Sensitivity::Relaxed,
            "strict" => Sensitivity::Strict,
            _ => Sensitivity::Normal,
        }
    }
    /// Cosine score a window needs against the active profile to be kept.
    pub fn threshold(self) -> f32 {
        match self {
            Sensitivity::Relaxed => 0.25,
            Sensitivity::Normal => 0.33,
            Sensitivity::Strict => 0.40,
        }
    }
}

/// Split speech segments (16 kHz sample ranges) into windows.
pub fn windows(segs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut w = vec![];
    for &(s, e) in segs {
        if e <= s {
            continue;
        }
        let n = ((e - s) / WIN).max(1);
        for k in 0..n {
            w.push((s + k * WIN, if k == n - 1 { e } else { s + (k + 1) * WIN }));
        }
    }
    w
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Matched against an enrolled profile.
    Profile,
    /// No profile: the speaker with the most speech (energy x duration).
    Dominant,
    /// A profile exists but no window matched it: the dominant speaker is
    /// kept rather than dropping everything.
    ProfileNoneDominant,
    /// Nothing could be judged (only short windows): everything kept.
    KeptAll,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub keep: Vec<bool>,
    pub mode: Mode,
    /// Index into the profiles of the voice that was kept (Profile mode).
    pub profile: Option<usize>,
    /// Mean score of the kept judged windows against that profile.
    pub score: f32,
    /// Seconds of speech dropped as another voice.
    pub dropped_secs: f32,
    /// Normalised mean of the kept windows that matched the profile with high
    /// confidence (>= voice::ADAPT): the only audio the profile adapts from.
    pub adapt: Option<Vec<f32>>,
    pub adapt_secs: f32,
}

impl Decision {
    pub fn all_kept(&self) -> bool {
        self.keep.iter().all(|k| *k)
    }
}

/// Decide which windows to keep. `embs[i]` is window i's embedding (None when
/// it was too short to embed), `energy[i]` its RMS. `profiles` are the
/// enrolled centroids (may be empty). Never drops everything.
pub fn decide(wins: &[(usize, usize)], embs: &[Option<Vec<f32>>], energy: &[f32], profiles: &[Vec<f32>], sens: Sensitivity) -> Decision {
    let n = wins.len();
    let len = |i: usize| wins[i].1.saturating_sub(wins[i].0);
    let judged: Vec<usize> = (0..n).filter(|&i| len(i) >= MIN_JUDGE && embs.get(i).map(|e| e.is_some()).unwrap_or(false)).collect();
    let mut d = Decision { keep: vec![true; n], mode: Mode::KeptAll, profile: None, score: 0.0, dropped_secs: 0.0, adapt: None, adapt_secs: 0.0 };
    if judged.is_empty() {
        return d;
    }
    let unit: Vec<Option<Vec<f32>>> = (0..n).map(|i| if judged.contains(&i) { embs[i].as_ref().map(|e| normalize(e)) } else { None }).collect();
    let u = |i: usize| unit[i].as_ref().unwrap();
    let thr = sens.threshold();
    let mut keep: Vec<Option<bool>> = vec![None; n];

    // 1. The enrolled voice with the most matching speech in this take.
    let mut best: Option<(usize, f32, f32)> = None; // (profile, matched secs, mean score)
    for (p, prof) in profiles.iter().enumerate() {
        let (mut secs, mut sum, mut cnt) = (0.0f32, 0.0f32, 0);
        for &i in &judged {
            let s = cosine(u(i), prof);
            if s >= thr {
                secs += len(i) as f32 / RATE as f32;
                sum += s;
                cnt += 1;
            }
        }
        if cnt > 0 {
            let mean = sum / cnt as f32;
            if best.map(|(_, bs, bm)| secs > bs || (secs == bs && mean > bm)).unwrap_or(true) {
                best = Some((p, secs, mean));
            }
        }
    }
    if let Some((p, _, mean)) = best {
        let prof = &profiles[p];
        let mut acc: Vec<f32> = vec![];
        for &i in &judged {
            let s = cosine(u(i), prof);
            keep[i] = Some(s >= thr);
            if s >= ADAPT {
                let w = len(i) as f32 / RATE as f32;
                if acc.is_empty() {
                    acc = vec![0.0; u(i).len()];
                }
                for (a, x) in acc.iter_mut().zip(u(i)) {
                    *a += x * w;
                }
                d.adapt_secs += w;
            }
        }
        if !acc.is_empty() {
            d.adapt = Some(normalize(&acc));
        }
        d.mode = Mode::Profile;
        d.profile = Some(p);
        d.score = mean;
    } else {
        // 2. No profile, or none matched: keep the dominant speaker.
        let mut clusters: Vec<(Vec<usize>, Vec<f32>, f32)> = vec![]; // members, weighted sum, weight
        let mut order = judged.clone();
        order.sort_by(|a, b| len(*b).cmp(&len(*a)).then(a.cmp(b)));
        for &i in &order {
            let w = len(i) as f32 / RATE as f32 * energy.get(i).copied().unwrap_or(1.0).max(1e-6);
            let mut bi = None;
            let mut bs = -2.0f32;
            for (k, c) in clusters.iter().enumerate() {
                let s = cosine(u(i), &c.1);
                if s > bs {
                    bs = s;
                    bi = Some(k);
                }
            }
            match bi {
                Some(k) if bs >= CLUSTER => {
                    let c = &mut clusters[k];
                    c.0.push(i);
                    for (a, x) in c.1.iter_mut().zip(u(i)) {
                        *a += x * w;
                    }
                    c.2 += w;
                }
                _ => clusters.push((vec![i], u(i).iter().map(|x| x * w).collect(), w)),
            }
        }
        let dom = clusters.iter().fold(None::<&(Vec<usize>, Vec<f32>, f32)>, |b, c| match b {
            Some(b) if b.2 >= c.2 => Some(b),
            _ => Some(c),
        });
        let dom = dom.unwrap();
        for &i in &judged {
            keep[i] = Some(dom.0.contains(&i) || cosine(u(i), &dom.1) >= DOMINANT_KEEP);
        }
        d.mode = if profiles.is_empty() { Mode::Dominant } else { Mode::ProfileNoneDominant };
    }

    // 3. Short windows follow their neighbours: dropped only between two dropped windows.
    for i in 0..n {
        d.keep[i] = match keep[i] {
            Some(k) => k,
            None => {
                let prev = judged.iter().rev().find(|&&j| j < i && wins[i].0.saturating_sub(wins[j].1) < NEIGHBOUR).map(|&j| keep[j] == Some(false));
                let next = judged.iter().find(|&&j| j > i && wins[j].0.saturating_sub(wins[i].1) < NEIGHBOUR).map(|&j| keep[j] == Some(false));
                !(prev == Some(true) && next == Some(true))
            }
        };
        if !d.keep[i] {
            d.dropped_secs += len(i) as f32 / RATE as f32;
        }
    }
    d
}

/// The transcript with the words spoken in dropped windows taken out.
/// `tokens` / `times` are the speech model's tokens (a token starting with a
/// space begins a word) and their start times in seconds from the start of
/// the input. When every window is kept the original text is returned as is.
pub fn mask(text: &str, tokens: &[String], times: &[f32], wins: &[(usize, usize)], d: &Decision) -> String {
    if d.all_kept() || tokens.is_empty() || tokens.len() != times.len() {
        return text.to_string();
    }
    // Words: (text, start sample).
    let mut words: Vec<(String, usize)> = vec![];
    for (t, &s) in tokens.iter().zip(times) {
        let at = (s.max(0.0) * RATE as f32) as usize;
        if t.starts_with(' ') || words.is_empty() {
            words.push((t.clone(), at));
        } else {
            words.last_mut().unwrap().0.push_str(t);
        }
    }
    let mut out = String::new();
    for (w, at) in words {
        // The window holding the word's start, else the nearest one.
        let mut best = None;
        let mut bd = usize::MAX;
        for (k, &(a, b)) in wins.iter().enumerate() {
            let dist = if a <= at && at < b { 0 } else if at < a { a - at } else { at - b + 1 };
            if dist < bd {
                bd = dist;
                best = Some(k);
            }
        }
        if best.map(|k| d.keep[k]).unwrap_or(true) {
            out.push_str(&w);
        }
    }
    let out = out.trim().to_string();
    // A dropped stretch at the start can leave a lowercase first word.
    let mut c = out.chars();
    match c.next() {
        Some(f) if f.is_lowercase() && text.chars().next().map(|x| x.is_uppercase()).unwrap_or(false) => f.to_uppercase().collect::<String>() + c.as_str(),
        _ => out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(v: &[f32]) -> Option<Vec<f32>> {
        Some(v.to_vec())
    }

    #[test]
    fn splits_segments() {
        assert_eq!(windows(&[(0, 8_000)]), vec![(0, 8_000)]);
        assert_eq!(windows(&[(0, 30_000)]), vec![(0, 30_000)]);
        assert_eq!(windows(&[(100, 100 + 45_000)]), vec![(100, 20_100), (20_100, 45_100)]);
        assert_eq!(windows(&[(0, 0), (10, 9)]), vec![]);
    }

    #[test]
    fn profile_drops_other_voice() {
        let me = vec![1.0, 0.0, 0.0];
        let wins = windows(&[(0, 20_000), (24_000, 44_000), (48_000, 68_000)]);
        let embs = vec![e(&[0.9, 0.1, 0.0]), e(&[0.0, 1.0, 0.1]), e(&[0.8, 0.0, 0.2])];
        let d = decide(&wins, &embs, &[0.1; 3], &[me], Sensitivity::Normal);
        assert_eq!(d.keep, vec![true, false, true]);
        assert_eq!(d.mode, Mode::Profile);
        assert_eq!(d.profile, Some(0));
        assert!((d.dropped_secs - 1.25).abs() < 1e-3);
        assert!(d.adapt.is_some() && d.adapt_secs > 2.0);
        // Masking: words in the middle window go.
        let toks: Vec<String> = [" Hello", " there", " other", " guy", " bye"].iter().map(|s| s.to_string()).collect();
        let times = [0.2, 0.8, 1.6, 2.4, 3.2];
        assert_eq!(mask("Hello there other guy bye", &toks, &times, &wins, &d), "Hello there bye");
    }

    #[test]
    fn never_drops_everything() {
        let wins = windows(&[(0, 20_000), (24_000, 44_000)]);
        let embs = vec![e(&[0.0, 1.0, 0.0]), e(&[0.0, 0.9, 0.1])];
        let d = decide(&wins, &embs, &[0.1, 0.1], &[vec![1.0, 0.0, 0.0]], Sensitivity::Strict);
        assert_eq!(d.keep, vec![true, true]);
        assert_eq!(d.mode, Mode::ProfileNoneDominant);
    }

    #[test]
    fn dominant_without_profile() {
        let wins = windows(&[(0, 20_000), (24_000, 44_000), (48_000, 68_000), (70_000, 85_000)]);
        let embs = vec![e(&[1.0, 0.0]), e(&[0.95, 0.05]), e(&[0.0, 1.0]), e(&[0.9, 0.1])];
        let d = decide(&wins, &embs, &[0.1; 4], &[], Sensitivity::Normal);
        assert_eq!(d.keep, vec![true, true, false, true]);
        assert_eq!(d.mode, Mode::Dominant);
    }

    #[test]
    fn short_words_follow_neighbours() {
        let me = vec![1.0, 0.0];
        // "okay" (0.4 s) after a bystander: only one dropped neighbour -> kept.
        let wins = vec![(0, 20_000), (22_000, 42_000), (46_000, 52_400)];
        let embs = vec![e(&[1.0, 0.0]), e(&[0.0, 1.0]), e(&[0.0, 1.0])];
        let d = decide(&wins, &embs, &[0.1; 3], &[me.clone()], Sensitivity::Normal);
        assert_eq!(d.keep, vec![true, false, true]);
        // A short bit between two dropped windows goes.
        let wins = vec![(0, 20_000), (22_000, 42_000), (44_000, 48_000), (50_000, 70_000)];
        let embs = vec![e(&[1.0, 0.0]), e(&[0.0, 1.0]), None, e(&[0.1, 1.0])];
        let d = decide(&wins, &embs, &[0.1; 4], &[me.clone()], Sensitivity::Normal);
        assert_eq!(d.keep, vec![true, false, false, false]);
        // Only short windows: everything kept.
        let d = decide(&[(0, 5_000)], &[e(&[0.0, 1.0])], &[0.1], &[me], Sensitivity::Strict);
        assert_eq!(d.keep, vec![true]);
        assert_eq!(d.mode, Mode::KeptAll);
    }

    #[test]
    fn mask_keeps_text_when_nothing_dropped() {
        let d = Decision { keep: vec![true], mode: Mode::Profile, profile: Some(0), score: 0.7, dropped_secs: 0.0, adapt: None, adapt_secs: 0.0 };
        assert_eq!(mask("Hi, you.", &[" Hi".into(), ",".into(), " you".into(), ".".into()], &[0.1, 0.2, 0.3, 0.4], &[(0, 16_000)], &d), "Hi, you.");
    }

    #[test]
    fn mask_recapitalises_first_word() {
        let d = Decision { keep: vec![false, true], mode: Mode::Profile, profile: Some(0), score: 0.7, dropped_secs: 1.0, adapt: None, adapt_secs: 0.0 };
        let toks: Vec<String> = [" Stop", " it.", " then", " we", " go"].iter().map(|s| s.to_string()).collect();
        assert_eq!(mask("Stop it. then we go", &toks, &[0.1, 0.5, 1.5, 1.7, 1.9], &[(0, 16_000), (20_000, 40_000)], &d), "Then we go");
    }

    #[test]
    fn sensitivity() {
        assert!(Sensitivity::Relaxed.threshold() < Sensitivity::Normal.threshold());
        assert!(Sensitivity::Normal.threshold() < Sensitivity::Strict.threshold());
        assert_eq!(Sensitivity::parse("strict"), Sensitivity::Strict);
        assert_eq!(Sensitivity::parse("?"), Sensitivity::Normal);
    }
}
