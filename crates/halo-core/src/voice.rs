//! Speaker-embedding math: cosine matching, centroid adaptation, confidence and
//! the "getting used to your voice" level.

use serde::{Deserialize, Serialize};

pub fn normalize(v: &[f32]) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n <= f32::EPSILON {
        return v.to_vec();
    }
    v.iter().map(|x| x / n).collect()
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let (mut d, mut na, mut nb) = (0.0f32, 0.0f32, 0.0f32);
    for i in 0..a.len() {
        d += a[i] * b[i];
        na += a[i] * a[i];
        nb += b[i] * b[i];
    }
    if na <= f32::EPSILON || nb <= f32::EPSILON {
        return 0.0;
    }
    d / (na.sqrt() * nb.sqrt())
}

/// Mean of several embeddings, normalised (used for enrollment).
pub fn centroid(embs: &[Vec<f32>]) -> Option<Vec<f32>> {
    let first = embs.first()?;
    let mut acc = vec![0.0f32; first.len()];
    for e in embs {
        if e.len() != acc.len() {
            continue;
        }
        let e = normalize(e);
        for (a, x) in acc.iter_mut().zip(e) {
            *a += x;
        }
    }
    Some(normalize(&acc))
}

/// Move a stored centroid toward a new embedding. `n` is how many samples the
/// centroid already represents; the weight is capped so the profile keeps
/// adapting slowly (a running average over at most `cap` samples).
pub fn adapt(c: &[f32], e: &[f32], n: u32, cap: u32) -> Vec<f32> {
    if c.len() != e.len() {
        return c.to_vec();
    }
    let w = (n.min(cap)) as f32;
    let e = normalize(e);
    let c = normalize(c);
    let mixed: Vec<f32> = c.iter().zip(e.iter()).map(|(a, b)| (a * w + b) / (w + 1.0)).collect();
    normalize(&mixed)
}

/// Cosine similarity thresholds tuned for 3D-Speaker ERes2Net embeddings.
pub const MATCH: f32 = 0.50;
pub const WEAK_MATCH: f32 = 0.38;
/// Only adapt a profile from confident matches, so it doesn't drift to someone else.
pub const ADAPT: f32 = 0.60;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Match {
    pub index: usize,
    pub score: f32,
    /// 0-100, shown on the pill chip.
    pub confidence: u8,
    /// Above [`MATCH`]; below that it's an unknown voice.
    pub confident: bool,
}

/// Best match among profiles. Returns `None` when there are no profiles or the
/// best score is below [`WEAK_MATCH`] (an unknown voice).
pub fn best_match(e: &[f32], profiles: &[Vec<f32>]) -> Option<Match> {
    let mut best: Option<(usize, f32)> = None;
    for (i, p) in profiles.iter().enumerate() {
        let s = cosine(e, p);
        if best.map(|(_, b)| s > b).unwrap_or(true) {
            best = Some((i, s));
        }
    }
    let (index, score) = best?;
    if score < WEAK_MATCH {
        return None;
    }
    // When two profiles are close, confidence drops with the margin.
    let second = profiles.iter().enumerate().filter(|(i, _)| *i != index).map(|(_, p)| cosine(e, p)).fold(-1.0f32, f32::max);
    let margin = if second > -1.0 { (score - second).max(0.0) } else { 0.3 };
    Some(Match { index, score, confidence: confidence(score, margin), confident: score >= MATCH })
}

/// Map cosine score + margin to a friendly 0-100 confidence.
pub fn confidence(score: f32, margin: f32) -> u8 {
    let base = ((score - WEAK_MATCH) / (0.80 - WEAK_MATCH)).clamp(0.0, 1.0);
    let m = (margin / 0.25).clamp(0.0, 1.0);
    let c = 50.0 + 49.0 * (0.7 * base + 0.3 * m);
    c.round().clamp(1.0, 99.0) as u8
}

/// "Getting used to your voice": level 1-5 from minutes of speech learned.
/// Returns (level, progress within the level 0..1, minutes to the next level).
pub fn adaptation_level(minutes: f64) -> (u8, f64, f64) {
    const STEPS: [f64; 5] = [0.0, 3.0, 12.0, 30.0, 60.0];
    let mut level = 1u8;
    for (i, s) in STEPS.iter().enumerate() {
        if minutes >= *s {
            level = i as u8 + 1;
        }
    }
    if level as usize >= STEPS.len() {
        return (5, 1.0, 0.0);
    }
    let lo = STEPS[level as usize - 1];
    let hi = STEPS[level as usize];
    (level, ((minutes - lo) / (hi - lo)).clamp(0.0, 1.0), (hi - minutes).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_and_centroid() {
        assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!(cosine(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
        let c = centroid(&[vec![1.0, 0.0], vec![0.0, 1.0]]).unwrap();
        assert!((c[0] - c[1]).abs() < 1e-6);
        let a = adapt(&[1.0, 0.0], &[0.0, 1.0], 3, 50);
        assert!(a[0] > a[1] && a[1] > 0.0);
    }

    #[test]
    fn matching() {
        let profiles = vec![vec![1.0, 0.0, 0.0], vec![0.0, 1.0, 0.0]];
        let m = best_match(&[0.9, 0.1, 0.0], &profiles).unwrap();
        assert_eq!(m.index, 0);
        assert!(m.confident && m.confidence > 80);
        assert!(best_match(&[0.0, 0.0, 1.0], &profiles).is_none());
        assert!(best_match(&[1.0], &[]).is_none());
    }

    #[test]
    fn levels() {
        assert_eq!(adaptation_level(0.0).0, 1);
        let (l, p, left) = adaptation_level(42.0);
        assert_eq!(l, 4);
        assert!((p - 0.4).abs() < 1e-9 && (left - 18.0).abs() < 1e-9);
        assert_eq!(adaptation_level(99.0), (5, 1.0, 0.0));
    }
}
