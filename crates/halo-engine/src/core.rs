//! The heavy front of the release path, shared by the app and halo-bench:
//! speech -> text and the speaker embedding, side by side.

use crate::speaker::SpeakerId;
use crate::stt::{Stt, Timed};
use crate::vad::Input;
use std::time::Instant;

#[derive(Debug, Clone, Default)]
pub struct Heard {
    pub raw: String,
    /// The speech model's tokens and their start times (s), for masking
    /// other voices out (halo_core::focus::mask).
    pub tokens: Vec<String>,
    pub times: Vec<f32>,
    pub embedding: Option<Vec<f32>>,
    pub stt_ms: f64,
    pub speaker_ms: f64,
}

/// Transcribe `samples` (16 kHz) and, when `spk` is given, embed the last
/// 30 s of them. `parallel` runs the two at once (v0.1.6 ran them in series).
pub fn hear(stt: &Stt, spk: Option<&SpeakerId>, samples: &[f32], parallel: bool) -> Result<Heard, String> {
    let tail = &samples[samples.len().saturating_sub(16_000 * 30)..];
    let embed = |s: &SpeakerId| {
        let t = Instant::now();
        let e = s.embed(tail).ok().flatten();
        (e, t.elapsed().as_secs_f64() * 1000.0)
    };
    let transcribe = || {
        let t = Instant::now();
        let r = stt.transcribe_timed(samples);
        (r, t.elapsed().as_secs_f64() * 1000.0)
    };
    let ((raw, stt_ms), (embedding, speaker_ms)) = match (spk, parallel) {
        (Some(s), true) => std::thread::scope(|sc| {
            let h = sc.spawn(|| embed(s));
            let a = transcribe();
            (a, h.join().unwrap_or((None, 0.0)))
        }),
        (Some(s), false) => {
            let a = transcribe();
            (a, embed(s))
        }
        (None, _) => (transcribe(), (None, 0.0)),
    };
    let t = raw?;
    Ok(Heard { raw: t.text, tokens: t.tokens, times: t.times, embedding, stt_ms, speaker_ms })
}

/// Words a chunk that ends with a period can't be followed by mid-sentence
/// unless the period was the chunk cut's doing: "...my coffee. And then" ->
/// "...my coffee and then". (A chunk ends in the middle of a pause, so the
/// speech model sometimes closes the sentence there.)
const JOINERS: &[&str] = &["and", "but", "or", "so", "because", "which", "that", "to", "of", "in", "on", "at", "for", "with", "as", "than", "then", "the", "a", "an", "if", "when", "while", "where"];

/// Join chunk transcripts: word times shifted to the take, a space between
/// chunks, and a period the cut produced taken back (see JOINERS).
pub fn join_chunks(parts: &[(Timed, f32)]) -> Timed {
    let mut out = Timed::default();
    for (t, start) in parts {
        if t.text.trim().is_empty() {
            continue;
        }
        let mut text = t.text.trim().to_string();
        let mut tokens = t.tokens.clone();
        let first = text.split_whitespace().next().unwrap_or("").trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
        if out.text.ends_with('.') && !out.text.ends_with("..") && JOINERS.contains(&first.as_str()) {
            out.text.pop();
            if let Some(last) = out.tokens.last_mut() {
                if last.trim() == "." {
                    out.tokens.pop();
                    out.times.pop();
                } else if last.ends_with('.') {
                    last.pop();
                }
            }
            text = lower_first(&text);
            if let Some(f) = tokens.iter_mut().find(|x| !x.trim().is_empty()) {
                *f = lower_first(f);
            }
        } else if !out.text.is_empty() && !out.text.ends_with(['.', '?', '!']) && JOINERS.contains(&first.as_str()) {
            // "...the forged check," + "Then the young man": the chunk's
            // capital is the cut's doing too.
            text = lower_first(&text);
            if let Some(f) = tokens.iter_mut().find(|x| !x.trim().is_empty()) {
                *f = lower_first(f);
            }
        }
        if !out.text.is_empty() {
            out.text.push(' ');
            if let Some(f) = tokens.first_mut() {
                if !f.starts_with(' ') {
                    f.insert(0, ' ');
                }
            }
        }
        out.text.push_str(&text);
        if tokens.len() == t.times.len() {
            out.times.extend(t.times.iter().map(|x| x + start));
            out.tokens.extend(tokens);
        }
    }
    out
}

fn lower_first(s: &str) -> String {
    let lead: String = s.chars().take_while(|c| c.is_whitespace()).collect();
    let rest = &s[lead.len()..];
    let mut c = rest.chars();
    match c.next() {
        Some(f) => lead + &f.to_lowercase().collect::<String>() + c.as_str(),
        None => s.to_string(),
    }
}

/// `hear` for a chunked input (v0.2.2): each chunk through the speech
/// model's memo (chunks done while the key was held cost nothing now), then
/// joined. The speaker embedding (when asked) covers the last 30 s.
pub fn hear_input(stt: &Stt, spk: Option<&SpeakerId>, input: &Input, parallel: bool) -> Result<Heard, String> {
    if input.chunks.len() <= 1 {
        let one = input.chunks.first().map(|c| c.as_slice()).unwrap_or(&[]);
        let tail = &one[one.len().saturating_sub(16_000 * 30)..];
        let embed = |s: &SpeakerId| {
            let t = Instant::now();
            let e = s.embed(tail).ok().flatten();
            (e, t.elapsed().as_secs_f64() * 1000.0)
        };
        let transcribe = || {
            let t = Instant::now();
            let r = stt.transcribe_memo(one);
            (r, t.elapsed().as_secs_f64() * 1000.0)
        };
        let ((raw, stt_ms), (embedding, speaker_ms)) = match (spk, parallel) {
            (Some(s), true) => std::thread::scope(|sc| {
                let h = sc.spawn(|| embed(s));
                let a = transcribe();
                (a, h.join().unwrap_or((None, 0.0)))
            }),
            (Some(s), false) => {
                let a = transcribe();
                (a, embed(s))
            }
            (None, _) => (transcribe(), (None, 0.0)),
        };
        let t = raw?;
        return Ok(Heard { raw: t.text, tokens: t.tokens, times: t.times, embedding, stt_ms, speaker_ms });
    }
    let all = input.concat();
    let tail = &all[all.len().saturating_sub(16_000 * 30)..];
    let run = || -> Result<(Timed, f64), String> {
        let t = Instant::now();
        let mut parts = vec![];
        for (c, s) in input.chunks.iter().zip(&input.starts) {
            parts.push((stt.transcribe_memo(c)?, *s));
        }
        Ok((join_chunks(&parts), t.elapsed().as_secs_f64() * 1000.0))
    };
    let embed = |s: &SpeakerId| {
        let t = Instant::now();
        let e = s.embed(tail).ok().flatten();
        (e, t.elapsed().as_secs_f64() * 1000.0)
    };
    let (r, (embedding, speaker_ms)) = match spk {
        Some(s) if parallel => std::thread::scope(|sc| {
            let h = sc.spawn(|| embed(s));
            let a = run();
            (a, h.join().unwrap_or((None, 0.0)))
        }),
        Some(s) => {
            let a = run();
            (a, embed(s))
        }
        None => (run(), (None, 0.0)),
    };
    let (t, stt_ms) = r?;
    Ok(Heard { raw: t.text, tokens: t.tokens, times: t.times, embedding, stt_ms, speaker_ms })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tm(text: &str, toks: &[&str]) -> Timed {
        Timed { text: text.into(), tokens: toks.iter().map(|s| s.to_string()).collect(), times: (0..toks.len()).map(|i| i as f32 * 0.1).collect() }
    }

    #[test]
    fn chunks_join_and_cut_periods_come_back() {
        let a = tm("I had my coffee.", &[" I", " had", " my", " coffee", "."]);
        let b = tm("And then I left.", &[" And", " then", " I", " left", "."]);
        let j = join_chunks(&[(a.clone(), 0.0), (b, 5.0)]);
        assert_eq!(j.text, "I had my coffee and then I left.");
        assert_eq!(j.tokens.len(), j.times.len());
        assert_eq!(j.tokens.concat().trim(), "I had my coffee and then I left.");
        assert!((j.times[4] - 5.0).abs() < 1e-6);
        // A real new sentence keeps its period and capital.
        let c = tm("We went home.", &["We", " went", " home", "."]);
        let j = join_chunks(&[(a, 0.0), (c, 4.0)]);
        assert_eq!(j.text, "I had my coffee. We went home.");
        assert_eq!(j.tokens.concat().trim(), "I had my coffee. We went home.");
        // After a comma the chunk's capital goes; a real name keeps it.
        let d = tm("Of the forged check,", &[" Of", " the", " forged", " check", ","]);
        let e = tm("Then he left.", &[" Then", " he", " left", "."]);
        let j = join_chunks(&[(d.clone(), 0.0), (e, 3.0)]);
        assert_eq!(j.text, "Of the forged check, then he left.");
        assert_eq!(j.tokens.concat().trim(), "Of the forged check, then he left.");
        let f = tm("Rogers left.", &[" Rogers", " left", "."]);
        assert_eq!(join_chunks(&[(d, 0.0), (f, 3.0)]).text, "Of the forged check, Rogers left.");
    }
}
