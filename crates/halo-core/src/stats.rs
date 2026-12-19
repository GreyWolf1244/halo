//! Stats math for the Home and Stats pages. Rows come from the history
//! database with local day/hour already worked out by the caller.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Row {
    /// Local calendar day as days since 1970-01-01.
    pub day: i64,
    /// Local hour 0-23.
    pub hour: u8,
    pub app: String,
    pub speaker: String,
    pub words: u32,
    /// How long the user spoke.
    pub duration_ms: u32,
    /// Processing time from release to inserted.
    pub total_ms: u32,
    pub fillers: Vec<String>,
    pub final_text: String,
    /// Share of words cleanup changed (0..1).
    pub change_rate: f64,
    /// Words the user changed afterwards, when known.
    pub edited_words: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Count {
    pub label: String,
    pub count: u64,
    pub pct: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SpeakerStat {
    pub name: String,
    pub words: u64,
    pub dictations: u64,
    pub wpm: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Stats {
    pub total_words: u64,
    pub dictations: u64,
    pub speaking_minutes: f64,
    /// Average speaking speed (words per minute of speech).
    pub avg_wpm: f64,
    pub typing_wpm: f64,
    pub time_saved_min: f64,
    /// 0-100.
    pub accuracy: f64,
    /// "edits" when based on the user's own corrections, else "cleanup".
    pub accuracy_source: String,
    pub streak: u32,
    pub best_streak: u32,
    /// Words per day for the last 140 days (20 weeks), oldest first, ending today.
    pub heatmap: Vec<u64>,
    /// Day index (days since epoch) of heatmap[0].
    pub heatmap_start: i64,
    /// Words per day across the selected range, oldest first.
    pub per_day: Vec<u64>,
    pub per_day_start: i64,
    pub by_app: Vec<Count>,
    pub by_hour: Vec<u64>,
    pub fillers_total: u64,
    pub fillers: Vec<Count>,
    pub top_words: Vec<Count>,
    pub by_speaker: Vec<SpeakerStat>,
    // Home page
    pub today_words: u64,
    pub today_dictations: u64,
    pub today_time_saved_min: f64,
    /// Average words/day over the previous 30 active days.
    pub avg_words_per_day: f64,
    /// Monday..Sunday of the current week.
    pub week: Vec<u64>,
    pub week_total: u64,
    pub wpm_7d: f64,
}

const STOP: &[&str] = &[
    "the", "a", "an", "and", "or", "but", "to", "of", "in", "on", "at", "for", "with", "is", "are", "was", "were", "be", "it", "its", "i",
    "you", "we", "they", "he", "she", "that", "this", "so", "my", "me", "your", "our", "do", "dont", "im", "ill", "can", "will", "just",
    "if", "then", "there", "have", "has", "had", "not", "no", "yes", "yeah", "as", "by", "from", "up", "out", "about", "what", "when",
    "how", "all", "get", "got", "like", "um", "uh", "also", "would", "could", "should", "them", "their", "us", "been", "into", "than",
];

fn saved_minutes(r: &Row, typing_wpm: f64) -> f64 {
    let typing = r.words as f64 / typing_wpm.max(1.0);
    let spent = (r.duration_ms as f64 + r.total_ms as f64) / 60_000.0;
    typing - spent
}

fn streaks(days: &[i64], today: i64) -> (u32, u32) {
    // days: sorted unique active days
    let mut best = 0u32;
    let mut run = 0u32;
    let mut prev: Option<i64> = None;
    for &d in days {
        run = match prev {
            Some(p) if d == p + 1 => run + 1,
            _ => 1,
        };
        best = best.max(run);
        prev = Some(d);
    }
    // Current streak counts back from today (or yesterday, so it isn't 0 before your first dictation today).
    let set: std::collections::HashSet<i64> = days.iter().copied().collect();
    let mut cur = 0u32;
    let mut d = if set.contains(&today) { today } else { today - 1 };
    while set.contains(&d) {
        cur += 1;
        d -= 1;
    }
    (cur, best)
}

fn pct_counts(map: HashMap<String, u64>, top: usize) -> Vec<Count> {
    let total: u64 = map.values().sum();
    let mut v: Vec<(String, u64)> = map.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out: Vec<Count> = Vec::new();
    let mut other = 0u64;
    for (i, (label, count)) in v.into_iter().enumerate() {
        if i < top {
            out.push(Count { label, count, pct: 0.0 });
        } else {
            other += count;
        }
    }
    if other > 0 {
        out.push(Count { label: "Other".into(), count: other, pct: 0.0 });
    }
    for c in &mut out {
        c.pct = if total > 0 { (c.count as f64 * 1000.0 / total as f64).round() / 10.0 } else { 0.0 };
    }
    out
}

/// `range_days`: Some(7|30|365) or None for all time. `weekday_today`: 0 = Monday.
pub fn compute(rows: &[Row], today: i64, weekday_today: u8, range_days: Option<u32>, typing_wpm: f64) -> Stats {
    let mut s = Stats { typing_wpm, by_hour: vec![0; 24], week: vec![0; 7], ..Default::default() };
    let from = range_days.map(|n| today - n as i64 + 1);
    let in_range = |r: &&Row| from.map(|f| r.day >= f).unwrap_or(true) && r.day <= today;
    let sel: Vec<&Row> = rows.iter().filter(in_range).collect();

    // Totals over the range.
    let mut speak_ms = 0f64;
    let mut wpm_words = 0f64;
    let mut apps: HashMap<String, u64> = HashMap::new();
    let mut fillers: HashMap<String, u64> = HashMap::new();
    let mut top: HashMap<String, u64> = HashMap::new();
    let mut spk: HashMap<String, (u64, u64, f64)> = HashMap::new();
    let (mut edit_w, mut edit_total, mut change_sum, mut change_n) = (0u64, 0u64, 0f64, 0u64);
    for r in &sel {
        s.total_words += r.words as u64;
        s.dictations += 1;
        if r.words > 0 && r.duration_ms > 300 {
            speak_ms += r.duration_ms as f64;
            wpm_words += r.words as f64;
        }
        s.time_saved_min += saved_minutes(r, typing_wpm);
        *apps.entry(r.app.clone()).or_default() += r.words as u64;
        s.by_hour[(r.hour as usize).min(23)] += r.words as u64;
        for f in &r.fillers {
            *fillers.entry(f.clone()).or_default() += 1;
            s.fillers_total += 1;
        }
        for w in r.final_text.split_whitespace() {
            let n = crate::text::norm(w);
            if n.len() >= 3 && !STOP.contains(&n.as_str()) && !n.chars().all(|c| c.is_ascii_digit()) {
                *top.entry(n).or_default() += 1;
            }
        }
        let e = spk.entry(if r.speaker.is_empty() { "Unknown".into() } else { r.speaker.clone() }).or_default();
        e.0 += r.words as u64;
        e.1 += 1;
        e.2 += r.duration_ms as f64;
        if let Some(ew) = r.edited_words {
            edit_w += ew as u64;
            edit_total += r.words as u64;
        }
        change_sum += r.change_rate;
        change_n += 1;
    }
    s.time_saved_min = s.time_saved_min.max(0.0);
    s.speaking_minutes = speak_ms / 60_000.0;
    s.avg_wpm = if speak_ms > 0.0 { wpm_words / (speak_ms / 60_000.0) } else { 0.0 };
    if edit_total >= 50 {
        s.accuracy = (100.0 * (1.0 - edit_w as f64 / edit_total as f64)).clamp(0.0, 100.0);
        s.accuracy_source = "edits".into();
    } else {
        s.accuracy = if change_n > 0 { (100.0 * (1.0 - change_sum / change_n as f64)).clamp(0.0, 100.0) } else { 0.0 };
        s.accuracy_source = "cleanup".into();
    }
    s.by_app = pct_counts(apps, 4);
    s.fillers = pct_counts(fillers, 6).into_iter().filter(|c| c.label != "Other").collect();
    let mut tw = pct_counts(top, 12);
    tw.retain(|c| c.label != "Other");
    s.top_words = tw;
    let mut sp: Vec<SpeakerStat> = spk
        .into_iter()
        .map(|(name, (w, d, ms))| SpeakerStat { name, words: w, dictations: d, wpm: if ms > 0.0 { w as f64 / (ms / 60_000.0) } else { 0.0 } })
        .collect();
    sp.sort_by(|a, b| b.words.cmp(&a.words));
    s.by_speaker = sp;

    // Per-day series for the range (all time: since the first day, capped at 3 years).
    let first = rows.iter().map(|r| r.day).min().unwrap_or(today);
    let start = from.unwrap_or(first.max(today - 365 * 3)).min(today);
    let mut per_day = vec![0u64; (today - start + 1) as usize];
    let mut all_days: HashMap<i64, u64> = HashMap::new();
    for r in rows {
        *all_days.entry(r.day).or_default() += r.words as u64;
        if r.day >= start && r.day <= today {
            per_day[(r.day - start) as usize] += r.words as u64;
        }
    }
    s.per_day = per_day;
    s.per_day_start = start;

    // Heatmap: 20 weeks ending today.
    s.heatmap_start = today - 139;
    s.heatmap = (s.heatmap_start..=today).map(|d| *all_days.get(&d).unwrap_or(&0)).collect();

    let mut active: Vec<i64> = all_days.iter().filter(|(_, w)| **w > 0).map(|(d, _)| *d).filter(|d| *d <= today).collect();
    active.sort();
    let (cur, best) = streaks(&active, today);
    s.streak = cur;
    s.best_streak = best;

    // Home.
    let mut w7 = (0f64, 0f64);
    for r in rows {
        if r.day == today {
            s.today_words += r.words as u64;
            s.today_dictations += 1;
            s.today_time_saved_min += saved_minutes(r, typing_wpm);
        }
        if r.day > today - 7 && r.day <= today && r.words > 0 && r.duration_ms > 300 {
            w7.0 += r.words as f64;
            w7.1 += r.duration_ms as f64;
        }
        let monday = today - weekday_today as i64;
        if r.day >= monday && r.day <= today {
            s.week[(r.day - monday) as usize] += r.words as u64;
        }
    }
    s.today_time_saved_min = s.today_time_saved_min.max(0.0);
    s.week_total = s.week.iter().sum();
    s.wpm_7d = if w7.1 > 0.0 { w7.0 / (w7.1 / 60_000.0) } else { 0.0 };
    let prev: Vec<u64> = (today - 30..today).filter_map(|d| all_days.get(&d).copied()).filter(|w| *w > 0).collect();
    s.avg_words_per_day = if prev.is_empty() { 0.0 } else { prev.iter().sum::<u64>() as f64 / prev.len() as f64 };
    s
}

/// Civil-from-days (Howard Hinnant). Returns (year, month, day).
pub fn ymd(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 0 = Monday.
pub fn weekday(days: i64) -> u8 {
    ((days + 3).rem_euclid(7)) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(day: i64, words: u32, dur: u32, app: &str) -> Row {
        Row { day, hour: 9, app: app.into(), speaker: "Daniel".into(), words, duration_ms: dur, total_ms: 600, final_text: "robot intake robot".into(), ..Default::default() }
    }

    #[test]
    fn totals_wpm_saved() {
        let today = 20_441; // 2025-12-19
        let rows = vec![row(today, 140, 60_000, "Docs"), row(today, 60, 30_000, "Discord"), row(today - 1, 100, 40_000, "Docs")];
        let s = compute(&rows, today, weekday(today), None, 40.0);
        assert_eq!((s.total_words, s.dictations), (300, 3));
        // 300 words over 130 s of speech
        assert!((s.avg_wpm - 300.0 / (130.0 / 60.0)).abs() < 1e-6);
        // typing 300/40 = 7.5 min; spent 130 s + 1.8 s
        assert!((s.time_saved_min - (7.5 - 131.8 / 60.0)).abs() < 1e-6);
        assert_eq!(s.today_words, 200);
        assert_eq!(s.by_app[0], Count { label: "Docs".into(), count: 240, pct: 80.0 });
        assert_eq!(s.top_words[0].label, "robot");
        assert_eq!(s.by_hour[9], 300);
        assert_eq!(s.heatmap.len(), 140);
        assert_eq!(*s.heatmap.last().unwrap(), 200);
    }

    #[test]
    fn streak_math() {
        assert_eq!(streaks(&[1, 2, 3, 5, 6], 6), (2, 3));
        assert_eq!(streaks(&[1, 2, 3, 5, 6], 7), (2, 3)); // yesterday still counts
        assert_eq!(streaks(&[1, 2, 3], 9), (0, 3));
        assert_eq!(streaks(&[], 9), (0, 0));
    }

    #[test]
    fn ranges_and_accuracy() {
        let today = 1000;
        let mut rows: Vec<Row> = (0..40).map(|i| row(today - i, 10, 5000, "A")).collect();
        rows[0].change_rate = 0.5;
        let s = compute(&rows, today, 3, Some(7), 40.0);
        assert_eq!(s.dictations, 7);
        assert_eq!(s.per_day.len(), 7);
        assert_eq!(s.accuracy_source, "cleanup");
        assert!((s.accuracy - 100.0 * (1.0 - 0.5 / 7.0)).abs() < 1e-6);
        assert_eq!(s.streak, 40);
        for r in rows.iter_mut().take(10) {
            r.edited_words = Some(1);
        }
        let s = compute(&rows, today, 3, None, 40.0);
        assert_eq!(s.accuracy_source, "edits");
        assert!((s.accuracy - 90.0).abs() < 1e-6);
        assert_eq!(s.week, vec![10, 10, 10, 10, 0, 0, 0]);
    }

    #[test]
    fn calendar() {
        assert_eq!(ymd(0), (1970, 1, 1));
        assert_eq!(ymd(20_441), (2025, 12, 19));
        assert_eq!(weekday(0), 3); // Thursday
        assert_eq!(weekday(20_441), 4); // Friday
    }
}
