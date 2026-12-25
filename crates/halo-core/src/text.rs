//! Text post-processing for dictation.
//!
//! Order used by the app (see `pipeline.rs`):
//! 1. [`apply_voice_commands`] on the raw transcript ("new line", "scratch that", "all caps").
//! 2. [`correct_vocabulary`] with custom words + learned corrections.
//! 3. LLM cleanup (optional), then [`strip_fillers`] as a deterministic backstop.
//! 4. [`grammar_check`] (optional), [`restore_caps`], [`apply_replacements`], [`expand_snippets`].
//! 5. [`search_text`] when the target is a search box.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ---------------------------------------------------------------- helpers

/// Lowercase alphanumeric core of a token ("Hello," -> "hello", "don't" -> "dont").
pub fn norm(tok: &str) -> String {
    tok.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// Number of words (tokens containing a letter or digit).
pub fn word_count(s: &str) -> usize {
    s.split_whitespace().filter(|t| t.chars().any(|c| c.is_alphanumeric())).count()
}

/// Normalised words, for comparisons that ignore case and punctuation.
pub fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(norm).filter(|w| !w.is_empty()).collect()
}

fn is_sentence_end(tok: &str) -> bool {
    let t = tok.trim_end_matches(|c: char| c == '"' || c == '\'' || c == ')' || c == '”' || c == '’');
    t.ends_with('.') || t.ends_with('!') || t.ends_with('?')
}

fn capitalize_first(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut done = false;
    for c in s.chars() {
        if !done && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            done = true;
        } else {
            out.push(c);
        }
    }
    out
}

fn lowercase_first(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut done = false;
    for c in s.chars() {
        if !done && c.is_alphabetic() {
            out.extend(c.to_lowercase());
            done = true;
        } else {
            out.push(c);
        }
    }
    out
}

// ---------------------------------------------------------------- voice commands

#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Word(String),
    Break(&'static str),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CommandResult {
    pub text: String,
    /// Words the speaker asked to be ALL CAPS (re-applied after cleanup).
    pub caps: Vec<String>,
    /// Names of the commands that fired, for history/stats.
    pub fired: Vec<String>,
}

/// A user-defined spoken phrase that inserts literal text (`\n` allowed).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomCommand {
    pub phrase: String,
    pub output: String,
}

fn strip_trailing_comma(pieces: &mut [Piece]) {
    if let Some(Piece::Word(w)) = pieces.last_mut() {
        while w.ends_with(',') || w.ends_with(';') {
            w.pop();
        }
    }
}

/// Built-in commands: "new line", "new paragraph", "scratch that" / "delete that",
/// "all caps <word>". Plus any user-defined phrase commands.
pub fn apply_voice_commands(raw: &str, custom: &[CustomCommand]) -> CommandResult {
    let toks: Vec<&str> = raw.split_whitespace().collect();
    let n: Vec<String> = toks.iter().map(|t| norm(t)).collect();
    let customs: Vec<(Vec<String>, &CustomCommand)> = custom
        .iter()
        .map(|c| (c.phrase.split_whitespace().map(norm).filter(|w| !w.is_empty()).collect::<Vec<_>>(), c))
        .filter(|(p, _)| !p.is_empty())
        .collect();
    let mut out: Vec<Piece> = Vec::new();
    let mut caps = Vec::new();
    let mut fired = Vec::new();
    let mut i = 0;
    let at = |i: usize, a: &str, b: &str| i + 1 < n.len() && n[i] == a && n[i + 1] == b;
    while i < toks.len() {
        if at(i, "new", "paragraph") {
            strip_trailing_comma(&mut out);
            out.push(Piece::Break("\n\n"));
            fired.push("new paragraph".into());
            i += 2;
            continue;
        }
        if at(i, "new", "line") {
            strip_trailing_comma(&mut out);
            out.push(Piece::Break("\n"));
            fired.push("new line".into());
            i += 2;
            continue;
        }
        if at(i, "scratch", "that") || at(i, "delete", "that") {
            // Remove back to the previous sentence end (always at least one word).
            let mut popped = false;
            while let Some(p) = out.last() {
                match p {
                    Piece::Break(_) => break,
                    Piece::Word(w) => {
                        if popped && is_sentence_end(w) {
                            break;
                        }
                        out.pop();
                        popped = true;
                    }
                }
            }
            fired.push("scratch that".into());
            i += 2;
            continue;
        }
        if at(i, "all", "caps") && i + 2 < toks.len() {
            let w = toks[i + 2].to_uppercase();
            caps.push(norm(&w));
            out.push(Piece::Word(w));
            fired.push("all caps".into());
            i += 3;
            continue;
        }
        let mut matched = false;
        for (phrase, cmd) in &customs {
            let len = phrase.len();
            if i + len <= n.len() && n[i..i + len] == phrase[..] {
                let s = cmd.output.replace("\\n", "\n");
                // Keep the punctuation that followed the spoken phrase.
                let tail: String = toks[i + len - 1].chars().rev().take_while(|c| !c.is_alphanumeric()).collect::<Vec<_>>().into_iter().rev().collect();
                out.push(Piece::Word(format!("{s}{tail}")));
                fired.push(cmd.phrase.clone());
                i += len;
                matched = true;
                break;
            }
        }
        if matched {
            continue;
        }
        out.push(Piece::Word(toks[i].to_string()));
        i += 1;
    }
    // Join: spaces between words, none around breaks.
    let mut text = String::new();
    let mut prev_break = true;
    for p in &out {
        match p {
            Piece::Word(w) => {
                if w.is_empty() {
                    continue;
                }
                if !prev_break && !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(w);
                prev_break = false;
            }
            Piece::Break(b) => {
                while text.ends_with(' ') {
                    text.pop();
                }
                text.push_str(b);
                prev_break = true;
            }
        }
    }
    CommandResult { text: text.trim_matches(' ').to_string(), caps, fired }
}

/// Re-apply ALL CAPS words after the cleanup model (which may lowercase them).
pub fn restore_caps(text: &str, caps: &[String]) -> String {
    if caps.is_empty() {
        return text.to_string();
    }
    map_tokens(text, |tok| {
        let n = norm(tok);
        if !n.is_empty() && caps.contains(&n) {
            tok.to_uppercase()
        } else {
            tok.to_string()
        }
    })
}

/// Apply `f` to every whitespace-separated token, keeping the original whitespace.
fn map_tokens(text: &str, mut f: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut tok = String::new();
    for c in text.chars() {
        if c.is_whitespace() {
            if !tok.is_empty() {
                out.push_str(&f(&tok));
                tok.clear();
            }
            out.push(c);
        } else {
            tok.push(c);
        }
    }
    if !tok.is_empty() {
        out.push_str(&f(&tok));
    }
    out
}

// ---------------------------------------------------------------- fillers

pub const FILLERS: &[&str] = &["um", "umm", "uh", "uhh", "uhm", "er", "erm", "hmm", "mm", "mhm", "ah"];

pub fn is_filler(w: &str) -> bool {
    FILLERS.contains(&norm(w).as_str())
}

/// Deterministic filler removal ("um", "uh", ...). Fixes up the punctuation
/// and capitalisation around what it removes.
pub fn strip_fillers(text: &str) -> String {
    let mut lines_out = Vec::new();
    for line in text.split('\n') {
        lines_out.push(strip_fillers_line(line));
    }
    lines_out.join("\n")
}

fn strip_fillers_line(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut cap_next = false;
    for (i, tok) in text.split_whitespace().enumerate() {
        let core = norm(tok);
        if FILLERS.contains(&core.as_str()) && !tok.contains('-') {
            let end = tok.chars().last().unwrap_or(' ');
            if let Some(prev) = out.last_mut() {
                if matches!(end, '.' | '?' | '!') {
                    while prev.ends_with(',') {
                        prev.pop();
                    }
                    if !is_sentence_end(prev) {
                        prev.push(end);
                    }
                    cap_next = true;
                } else if end == ',' && prev.ends_with(',') {
                    prev.pop();
                }
            } else if i == 0 {
                cap_next = tok.chars().next().map(|c| c.is_uppercase()).unwrap_or(false);
            }
            continue;
        }
        let mut t = tok.to_string();
        if cap_next {
            t = capitalize_first(&t);
            cap_next = false;
        }
        out.push(t);
    }
    if out.is_empty() {
        return text.trim().to_string();
    }
    collapse_repeats(&mut out);
    out.join(" ")
}

/// Stutters and restarts the speech model writes out: "the, the intake",
/// "can you can you send", "I want to, I want to try". The earlier copy goes,
/// keeping its capital, and takes the later copy's trailing punctuation.
/// v0.1.8: this is what the rule-based cleanup (Speed mode, or Balanced when
/// the LLM wouldn't fit in its budget) does without the LLM. Single words in
/// OK_DOUBLES ("that that", "had had") are left alone unless a comma sits between them.
fn collapse_repeats(out: &mut Vec<String>) {
    let mut i = 0;
    while i < out.len() {
        let mut done = false;
        for n in (1..=4usize).rev() {
            if i + 2 * n > out.len() {
                continue;
            }
            let a: Vec<String> = out[i..i + n].iter().map(|t| norm(t)).collect();
            let b: Vec<String> = out[i + n..i + 2 * n].iter().map(|t| norm(t)).collect();
            if a.iter().any(|w| w.is_empty() || !w.chars().any(|c| c.is_alphabetic())) || a != b {
                continue;
            }
            // "that that" can be real English; "that, that" is a stutter.
            if n == 1 && OK_DOUBLES.contains(&a[0].as_str()) && !out[i].ends_with(',') {
                continue;
            }
            // Only the comma (or nothing) may sit inside the first copy's end:
            // "six. Six" is two sentences, not a stutter.
            if out[i + n - 1].ends_with(|c: char| matches!(c, '.' | '?' | '!' | ':' | ';')) {
                continue;
            }
            let (_, _, later_suf) = split_affixes(&out[i + 2 * n - 1]);
            let later_suf = later_suf.to_string();
            let (pre, core, _) = split_affixes(&out[i + n - 1]);
            let fixed = format!("{pre}{core}{later_suf}");
            out[i + n - 1] = fixed;
            out.drain(i + n..i + 2 * n);
            done = true;
            break;
        }
        if !done {
            i += 1;
        }
    }
}

// ---------------------------------------------------------------- dictionary

/// Find `needle` in `hay` case-insensitively (ASCII) at word boundaries.
/// Returns the byte range of the first match at or after `from`.
pub fn find_phrase(hay: &str, needle: &str, from: usize) -> Option<(usize, usize)> {
    let nl = needle.len();
    if nl == 0 || hay.len() < nl {
        return None;
    }
    let hb = hay.as_bytes();
    let mut i = from;
    while i + nl <= hay.len() {
        if hay.is_char_boundary(i) && hay.is_char_boundary(i + nl) && hay[i..i + nl].eq_ignore_ascii_case(needle) {
            let before_ok = i == 0 || !hay[..i].chars().last().map(|c| c.is_alphanumeric()).unwrap_or(false);
            let after_ok = i + nl == hay.len() || !hay[i + nl..].chars().next().map(|c| c.is_alphanumeric()).unwrap_or(false);
            if before_ok && after_ok {
                return Some((i, i + nl));
            }
        }
        i += 1;
        while i < hb.len() && !hay.is_char_boundary(i) {
            i += 1;
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Replacement {
    pub from: String,
    pub to: String,
}

/// Dictionary replacements ("vex code" -> "VEXcode", "my addr" -> "301 7th St").
pub fn apply_replacements(text: &str, reps: &[Replacement]) -> String {
    let mut s = text.to_string();
    for r in reps {
        let from = r.from.trim();
        if from.is_empty() {
            continue;
        }
        let mut pos = 0;
        while let Some((a, b)) = find_phrase(&s, from, pos) {
            s.replace_range(a..b, &r.to);
            pos = a + r.to.len();
        }
    }
    s
}

/// Snippets: a spoken trigger expands to stored text. A period the
/// recogniser put right after the trigger is dropped when the snippet ends a sentence itself.
pub fn expand_snippets(text: &str, snippets: &[Replacement]) -> (String, usize) {
    let mut s = text.to_string();
    let mut count = 0;
    for sn in snippets {
        let trig = sn.from.trim();
        if trig.is_empty() {
            continue;
        }
        let body = sn.to.replace("\\n", "\n");
        let mut pos = 0;
        while let Some((a, mut b)) = find_phrase(&s, trig, pos) {
            if s[b..].starts_with('.') && (body.ends_with('.') || body.ends_with('\n')) {
                b += 1;
            }
            s.replace_range(a..b, &body);
            pos = a + body.len();
            count += 1;
        }
    }
    (s, count)
}

// ---------------------------------------------------------------- vocabulary

/// Classic Soundex, enough to keep fuzzy vocab matches to words that sound alike.
pub fn soundex(w: &str) -> String {
    let w: Vec<char> = w.chars().filter(|c| c.is_ascii_alphabetic()).map(|c| c.to_ascii_lowercase()).collect();
    if w.is_empty() {
        return String::new();
    }
    let code = |c: char| match c {
        'b' | 'f' | 'p' | 'v' => '1',
        'c' | 'g' | 'j' | 'k' | 'q' | 's' | 'x' | 'z' => '2',
        'd' | 't' => '3',
        'l' => '4',
        'm' | 'n' => '5',
        'r' => '6',
        _ => '0',
    };
    let mut out = String::new();
    out.push(w[0].to_ascii_uppercase());
    let mut last = code(w[0]);
    for &c in &w[1..] {
        let d = code(c);
        if d != '0' && d != last {
            out.push(d);
            if out.len() == 4 {
                break;
            }
        }
        if c != 'h' && c != 'w' {
            last = d;
        }
    }
    while out.len() < 4 {
        out.push('0');
    }
    out
}

pub fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

fn split_affixes(tok: &str) -> (&str, &str, &str) {
    let start = tok.find(|c: char| c.is_alphanumeric()).unwrap_or(tok.len());
    let end = tok.rfind(|c: char| c.is_alphanumeric()).map(|i| i + tok[i..].chars().next().unwrap().len_utf8()).unwrap_or(start);
    (&tok[..start], &tok[start..end.max(start)], &tok[end.max(start)..])
}

/// Bias the transcript toward the user's custom words (and per-speaker
/// learned corrections). Exact matches ignoring case/spaces always apply
/// ("vex code" -> "VEXcode"); fuzzy matches need the same Soundex code and a
/// small edit distance, and only for words of 5+ letters.
pub fn correct_vocabulary(text: &str, vocab: &[String], learned: &HashMap<String, String>) -> (String, usize) {
    let vocab: Vec<(String, &String)> = vocab.iter().filter(|v| !v.trim().is_empty()).map(|v| (norm(v), v)).collect();
    let lines: Vec<&str> = text.split('\n').collect();
    let mut changes = 0;
    let mut out_lines = Vec::new();
    for line in lines {
        let toks: Vec<&str> = line.split_whitespace().collect();
        let mut out: Vec<String> = Vec::new();
        let mut i = 0;
        'outer: while i < toks.len() {
            // Multi-token joins first (3 then 2 tokens).
            for span in [3usize, 2] {
                if i + span <= toks.len() {
                    let joined: String = toks[i..i + span].iter().map(|t| norm(t)).collect();
                    if joined.len() >= 4 {
                        if let Some((_, v)) = vocab.iter().find(|(n, _)| *n == joined) {
                            let (pre, _, _) = split_affixes(toks[i]);
                            let (_, _, suf) = split_affixes(toks[i + span - 1]);
                            out.push(format!("{pre}{v}{suf}"));
                            changes += 1;
                            i += span;
                            continue 'outer;
                        }
                    }
                }
            }
            let tok = toks[i];
            let (pre, core, suf) = split_affixes(tok);
            let n = norm(core);
            let mut replaced: Option<String> = None;
            if let Some(fix) = learned.get(&n) {
                replaced = Some(fix.clone());
            } else if !n.is_empty() {
                if let Some((_, v)) = vocab.iter().find(|(vn, _)| *vn == n) {
                    if core != v.as_str() {
                        replaced = Some((*v).clone());
                    }
                } else if n.len() >= 5 && n.chars().all(|c| c.is_alphabetic()) {
                    let sx = soundex(&n);
                    let best = vocab
                        .iter()
                        .filter(|(vn, _)| vn.len() >= 5 && vn.chars().next() == n.chars().next() && soundex(vn) == sx)
                        .map(|(vn, v)| (levenshtein(vn, &n), *v))
                        .filter(|(d, _)| *d > 0 && *d <= if n.len() >= 8 { 2 } else { 1 })
                        .min_by_key(|(d, _)| *d);
                    if let Some((_, v)) = best {
                        replaced = Some(v.clone());
                    }
                }
            }
            match replaced {
                Some(r) if r != core => {
                    changes += 1;
                    out.push(format!("{pre}{r}{suf}"));
                }
                _ => out.push(tok.to_string()),
            }
            i += 1;
        }
        out_lines.push(out.join(" "));
    }
    (out_lines.join("\n"), changes)
}

/// Learn word-level corrections from an edit the user made to a dictation:
/// one-for-one substitutions only ("Ridge" fixed to "RIDGE"), never insertions.
pub fn learn_corrections(before: &str, after: &str) -> Vec<(String, String)> {
    let ops = diff_words(before, after);
    let mut out = Vec::new();
    let mut i = 0;
    while i < ops.len() {
        if let (DiffOp::Del(a), Some(DiffOp::Ins(b))) = (&ops[i], ops.get(i + 1)) {
            let (_, ac, _) = split_affixes(a);
            let (_, bc, _) = split_affixes(b);
            let prev_ok = i == 0 || matches!(ops[i - 1], DiffOp::Eq(_));
            let next_ok = i + 2 >= ops.len() || matches!(ops[i + 2], DiffOp::Eq(_));
            if prev_ok && next_ok && !ac.is_empty() && !bc.is_empty() && norm(ac) != norm(bc) {
                out.push((norm(ac), bc.to_string()));
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    out
}

// ---------------------------------------------------------------- grammar check

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    #[default]
    Casual,
    Formal,
    Verbatim,
}

impl Style {
    pub fn parse(s: &str) -> Style {
        match s.to_ascii_lowercase().as_str() {
            "formal" => Style::Formal,
            "verbatim" => Style::Verbatim,
            _ => Style::Casual,
        }
    }
}

const QUESTION_STARTS: &[&str] = &[
    "who", "what", "when", "where", "why", "how", "is", "are", "can", "could", "would", "do", "does", "did", "will",
    "should", "shall", "have", "has", "am", "was", "were", "which", "whose",
];
const OK_DOUBLES: &[&str] = &["had", "that", "very", "bye", "so", "no", "ha", "go", "knock", "really"];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CheckResult {
    pub text: String,
    pub fixes: usize,
}

/// The punctuation/grammar pass: spacing around punctuation, "i" -> "I",
/// sentence capitals, doubled words, and end punctuation (formal adds a final
/// period or question mark; casual drops a lone final period like people do in chat).
pub fn grammar_check(text: &str, style: Style) -> CheckResult {
    let mut fixes = 0;
    let mut lines = Vec::new();
    for line in text.split('\n') {
        let (l, f) = check_line(line, style);
        fixes += f;
        lines.push(l);
    }
    CheckResult { text: lines.join("\n"), fixes }
}

fn check_line(line: &str, style: Style) -> (String, usize) {
    let mut fixes = 0;
    // 1. Spacing: no space before , . ! ? ; : and collapse runs of spaces.
    let mut s = String::with_capacity(line.len());
    for c in line.trim().chars() {
        if matches!(c, ',' | '.' | '!' | '?' | ';' | ':') && s.ends_with(' ') {
            s.pop();
            fixes += 1;
        }
        if c == ' ' && s.ends_with(' ') {
            continue;
        }
        s.push(c);
    }
    // Space after , ; ! ? when glued to a following letter ("yes,please").
    let chars: Vec<char> = s.chars().collect();
    let mut t = String::with_capacity(s.len() + 8);
    for (i, &c) in chars.iter().enumerate() {
        t.push(c);
        if matches!(c, ',' | ';' | '!' | '?') {
            if let Some(&nx) = chars.get(i + 1) {
                let prev_digit = i > 0 && chars[i - 1].is_ascii_digit();
                if nx.is_alphabetic() && !(c == ',' && prev_digit) {
                    t.push(' ');
                    fixes += 1;
                }
            }
        }
    }
    if t.is_empty() {
        return (t, fixes);
    }
    // 2. Token fixes: i -> I, doubled words, sentence capitals.
    let toks: Vec<&str> = t.split(' ').collect();
    let mut out: Vec<String> = Vec::new();
    let mut cap_next = style != Style::Verbatim;
    for tok in toks {
        let n = norm(tok);
        let mut w = tok.to_string();
        let (pre, core, suf) = split_affixes(tok);
        if core == "i" || core.starts_with("i'") || core.starts_with("i’") {
            let fixed = format!("{pre}I{}{suf}", &core[1..]);
            if fixed != w {
                fixes += 1;
                w = fixed;
            }
        }
        if let Some(prev) = out.last() {
            let pn = norm(prev);
            let prev_has_punct = prev.ends_with(|c: char| !c.is_alphanumeric());
            if !n.is_empty() && pn == n && !prev_has_punct && !OK_DOUBLES.contains(&n.as_str()) && n.chars().all(|c| c.is_alphabetic()) {
                fixes += 1;
                // keep the later token's trailing punctuation
                let last = out.pop().unwrap();
                let (lp, _, _) = split_affixes(&last);
                let (_, c2, s2) = split_affixes(&w);
                w = format!("{lp}{c2}{s2}");
            }
        }
        if cap_next && w.chars().any(|c| c.is_alphabetic()) {
            let c = capitalize_first(&w);
            if c != w {
                fixes += 1;
            }
            w = c;
            cap_next = false;
        }
        if is_sentence_end(&w) && !looks_like_abbrev(&w) {
            cap_next = style != Style::Verbatim;
        }
        out.push(w);
    }
    let mut line = out.join(" ");
    // 3. End punctuation.
    let wc = word_count(&line);
    let ends_alnum = line.chars().last().map(|c| c.is_alphanumeric()).unwrap_or(false);
    match style {
        Style::Formal if ends_alnum && wc >= 3 => {
            let first = line.split_whitespace().next().map(norm).unwrap_or_default();
            line.push(if QUESTION_STARTS.contains(&first.as_str()) { '?' } else { '.' });
            fixes += 1;
        }
        Style::Casual if line.ends_with('.') && !line.ends_with("..") => {
            // Drop a lone final period when the whole line is a single sentence.
            let body = &line[..line.len() - 1];
            if !body.contains(['.', '!', '?']) && !looks_like_abbrev(line.split_whitespace().last().unwrap_or("")) {
                line.pop();
                fixes += 1;
            }
        }
        _ => {}
    }
    (line, fixes)
}

fn looks_like_abbrev(w: &str) -> bool {
    let n = w.trim_end_matches('.').to_lowercase();
    matches!(n.as_str(), "mr" | "mrs" | "ms" | "dr" | "st" | "vs" | "etc" | "e.g" | "i.e" | "jr" | "sr" | "a.m" | "p.m")
}

// ---------------------------------------------------------------- search boxes

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    /// Strip punctuation and the trailing period, lowercase ordinary words.
    #[default]
    Strip,
    /// Strip punctuation but keep capitalisation.
    StripKeepCase,
    /// Insert exactly like a normal field.
    Off,
}

/// Text for a search box: no trailing period, no commas/sentence punctuation,
/// lowercase-friendly. Keeps punctuation that's part of a token
/// ("3.5", "vex.com", "C++", "don't", "#hashtag") and keeps acronyms/custom words.
pub fn search_text(text: &str, mode: SearchMode, keep_case: &[String]) -> String {
    if mode == SearchMode::Off {
        return text.to_string();
    }
    let keep: Vec<String> = keep_case.iter().map(|w| norm(w)).collect();
    let mut out = Vec::new();
    for tok in text.split_whitespace() {
        // Strip leading/trailing sentence punctuation; keep inner punctuation.
        let t = tok
            .trim_start_matches(|c: char| matches!(c, '"' | '\'' | '(' | '“' | '‘' | '¿' | '¡'))
            .trim_end_matches(|c: char| matches!(c, '.' | ',' | '!' | '?' | ';' | ':' | '"' | '\'' | ')' | '”' | '’' | '…'));
        if t.is_empty() {
            continue;
        }
        let t = if mode == SearchMode::Strip {
            let letters: Vec<char> = t.chars().filter(|c| c.is_alphabetic()).collect();
            let acronym = letters.len() >= 2 && letters.iter().all(|c| c.is_uppercase());
            let mixed = t.chars().skip(1).any(|c| c.is_uppercase()); // VEXcode, iPhone
            if acronym || mixed || keep.contains(&norm(t)) || t == "I" {
                t.to_string()
            } else {
                t.to_lowercase()
            }
        } else {
            t.to_string()
        };
        out.push(t);
    }
    out.join(" ")
}

// ---------------------------------------------------------------- diff

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", content = "w", rename_all = "lowercase")]
pub enum DiffOp {
    Eq(String),
    Del(String),
    Ins(String),
}

/// Word-level LCS diff on whitespace tokens. Tokens compare equal when their
/// text matches exactly.
pub fn diff_words(a: &str, b: &str) -> Vec<DiffOp> {
    let a: Vec<&str> = a.split_whitespace().collect();
    let b: Vec<&str> = b.split_whitespace().collect();
    let (n, m) = (a.len(), b.len());
    if n * m > 4_000_000 {
        return a.iter().map(|w| DiffOp::Del(w.to_string())).chain(b.iter().map(|w| DiffOp::Ins(w.to_string()))).collect();
    }
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if a[i] == b[j] { dp[i + 1][j + 1] + 1 } else { dp[i + 1][j].max(dp[i][j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < n && j < m {
        if a[i] == b[j] {
            out.push(DiffOp::Eq(a[i].to_string()));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push(DiffOp::Del(a[i].to_string()));
            i += 1;
        } else {
            out.push(DiffOp::Ins(b[j].to_string()));
            j += 1;
        }
    }
    out.extend(a[i..].iter().map(|w| DiffOp::Del(w.to_string())));
    out.extend(b[j..].iter().map(|w| DiffOp::Ins(w.to_string())));
    out
}

/// Fillers present in `raw` that are gone from `cleaned` (normalised words).
pub fn removed_fillers(raw: &str, cleaned: &str) -> Vec<String> {
    let mut have: HashMap<String, i32> = HashMap::new();
    for w in words(cleaned) {
        *have.entry(w).or_default() += 1;
    }
    let mut out = Vec::new();
    for w in words(raw) {
        let is_f = FILLERS.contains(&w.as_str()) || w == "like";
        if !is_f {
            continue;
        }
        let c = have.entry(w.clone()).or_default();
        if *c > 0 {
            *c -= 1;
        } else {
            out.push(w);
        }
    }
    // "you know" as a phrase
    let rn = words(raw).join(" ");
    let cn = words(cleaned).join(" ");
    let k = rn.matches("you know").count().saturating_sub(cn.matches("you know").count());
    out.extend(std::iter::repeat("you know".to_string()).take(k));
    out
}

/// Share of words that changed between two texts (0..1), ignoring case/punctuation.
pub fn change_rate(a: &str, b: &str) -> f64 {
    let wa = words(a).join(" ");
    let wb = words(b).join(" ");
    let ops = diff_words(&wa, &wb);
    let total = word_count(&wa).max(1) as f64;
    let changed = ops.iter().filter(|o| matches!(o, DiffOp::Del(_))).count() as f64;
    (changed / total).min(1.0)
}

/// Capitalisation helpers re-exported for the pipeline.
pub fn sentence_case(s: &str) -> String {
    capitalize_first(s)
}
pub fn lower_first(s: &str) -> String {
    lowercase_first(s)
}

// ---------------------------------------------------------------- LLM gate

const NUMBER_WORDS: &[&str] = &[
    "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety", "hundred", "thousand", "million", "percent",
    "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
];
const CORRECTION_CUES: &[&[&str]] = &[
    &["no", "wait"], &["wait", "no"], &["i", "mean"], &["scratch", "that"], &["or", "rather"], &["no", "no"], &["sorry"],
    &["you", "know"], &["kind", "of", "like"], &["actually", "no"], &["let", "me", "rephrase"],
];

/// Does this transcript need the LLM cleanup pass, or is it already clean
/// enough for the rule-based passes (filler stripping, the grammar check)?
/// The LLM is the slowest stage on CPU, so it runs only when there is
/// something only it can fix: fillers and false starts, repeated phrases,
/// self-corrections ("six, no wait, seven"), "like" as a filler, a long run
/// with no punctuation at all, or (formal style) numbers to turn into digits.
pub fn needs_llm(text: &str, style: Style) -> bool {
    let w = words(text);
    if w.len() < 3 {
        return false;
    }
    if w.iter().any(|x| FILLERS.contains(&x.as_str())) {
        return true;
    }
    for i in 0..w.len() {
        // Doubled word ("the the") or phrase ("can you can you").
        if i + 1 < w.len() && w[i] == w[i + 1] && !OK_DOUBLES.contains(&w[i].as_str()) {
            return true;
        }
        if i + 3 < w.len() && w[i] == w[i + 2] && w[i + 1] == w[i + 3] {
            return true;
        }
        for cue in CORRECTION_CUES {
            if i + cue.len() <= w.len() && cue.iter().zip(&w[i..]).all(|(a, b)| *a == b) {
                return true;
            }
        }
    }
    // "like" as a filler: set off by commas ("I mean, like, it was").
    let lower = text.to_lowercase();
    if lower.contains(", like,") || lower.starts_with("like,") {
        return true;
    }
    if w.len() >= 12 && !text.chars().any(|c| matches!(c, '.' | ',' | '?' | '!')) {
        return true;
    }
    if style == Style::Formal && w.iter().any(|x| NUMBER_WORDS.contains(&x.as_str())) {
        return true;
    }
    false
}

/// A word that sounds like a vocabulary word (or a learned "misheard" word)
/// but isn't spelled as one: the LLM gets a look, since it can fix it in context.
pub fn vocab_suspect(text: &str, vocab: &[String], misheard: &[String]) -> bool {
    if vocab.is_empty() && misheard.is_empty() {
        return false;
    }
    let ws = words(text);
    let exact: Vec<String> = vocab.iter().map(|v| norm(v)).collect();
    if misheard.iter().any(|m| {
        let m = words(m);
        !m.is_empty() && ws.windows(m.len()).any(|w| w == m.as_slice())
    }) {
        return true;
    }
    let codes: Vec<String> = exact.iter().filter(|v| v.len() >= 3).map(|v| soundex(v)).collect();
    ws.iter().filter(|w| w.len() >= 3 && !exact.contains(w)).any(|w| codes.contains(&soundex(w)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn repeats_collapse() {
        assert_eq!(strip_fillers("So the, the intake keeps jamming."), "So the intake keeps jamming.");
        assert_eq!(strip_fillers("Hey can you can you send me the notes?"), "Hey can you send me the notes?");
        assert_eq!(strip_fillers("I want to, um, I want to try the new song."), "I want to try the new song.");
        assert_eq!(strip_fillers("I'll text you when I'm, uh, when I'm on my way."), "I'll text you when I'm on my way.");
        assert_eq!(strip_fillers("Thanks, that, that really helped."), "Thanks, that really helped.");
        assert_eq!(strip_fillers("I know that that is true."), "I know that that is true.");
        assert_eq!(strip_fillers("It was six. Six more to go."), "It was six. Six more to go.");
    }

    use super::*;

    #[test]
    fn commands_newline_paragraph() {
        let r = apply_voice_commands("Dear coach, new line I fixed the intake. New paragraph, see you Tuesday.", &[]);
        assert_eq!(r.text, "Dear coach\nI fixed the intake.\n\nsee you Tuesday.");
        assert_eq!(r.fired, vec!["new line", "new paragraph"]);
    }

    #[test]
    fn commands_scratch_that() {
        let r = apply_voice_commands("Meet at five. Actually six, scratch that. Meet at seven.", &[]);
        assert_eq!(r.text, "Meet at five. Meet at seven.");
        let r = apply_voice_commands("I'll be late. Scratch that.", &[]);
        assert_eq!(r.text, "");
        let r = apply_voice_commands("Hello there. I'll be late scratch that I'm on my way.", &[]);
        assert_eq!(r.text, "Hello there. I'm on my way.");
        let r = apply_voice_commands("Line one new line oops delete that line two", &[]);
        assert_eq!(r.text, "Line one\nline two");
    }

    #[test]
    fn commands_all_caps_and_custom() {
        let r = apply_voice_commands("This is all caps urgent today.", &[]);
        assert_eq!(r.text, "This is URGENT today.");
        assert_eq!(r.caps, vec!["urgent"]);
        assert_eq!(restore_caps("This is urgent today.", &r.caps), "This is URGENT today.");
        let c = vec![CustomCommand { phrase: "sign off".into(), output: "\\nThanks, Daniel".into() }];
        let r = apply_voice_commands("See you soon. Sign off.", &c);
        assert_eq!(r.text, "See you soon. \nThanks, Daniel.");
    }

    #[test]
    fn fillers() {
        assert_eq!(strip_fillers("Um, hey, are we still, uh, meeting at the park later?"), "Hey, are we still meeting at the park later?");
        assert_eq!(strip_fillers("So, um, basically yes."), "So basically yes.");
        assert_eq!(strip_fillers("I think so, uh."), "I think so.");
        assert_eq!(strip_fillers("Uh-oh, that broke."), "Uh-oh, that broke.");
        assert_eq!(strip_fillers("line one um\nuh line two"), "line one\nline two");
        assert_eq!(removed_fillers("Um so like I uh think", "So I think"), vec!["um", "like", "uh"]);
    }

    #[test]
    fn replacements_and_snippets() {
        let reps = vec![Replacement { from: "vex code".into(), to: "VEXcode".into() }];
        assert_eq!(apply_replacements("I opened Vex Code today, vex coder no", &reps), "I opened VEXcode today, vex coder no");
        let sn = vec![Replacement { from: "my address".into(), to: "301 7th Street NW.".into() }];
        let (s, n) = expand_snippets("Ship it to my address.", &sn);
        assert_eq!((s.as_str(), n), ("Ship it to 301 7th Street NW.", 1));
    }

    #[test]
    fn vocabulary() {
        let vocab = vec!["VEXcode".to_string(), "odometry".to_string(), "Ridge".to_string(), "Parakeet".to_string()];
        let (s, n) = correct_vocabulary("I wrote it in vex code with odomitry, then crossed the bridge.", &vocab, &HashMap::new());
        assert_eq!(s, "I wrote it in VEXcode with odometry, then crossed the bridge.");
        assert_eq!(n, 2);
        let mut learned = HashMap::new();
        learned.insert("pid".to_string(), "PID".to_string());
        let (s, _) = correct_vocabulary("tune the pid loop", &[], &learned);
        assert_eq!(s, "tune the PID loop");
        assert_eq!(learn_corrections("tune the pit loop", "tune the PID loop"), vec![("pit".to_string(), "PID".to_string())]);
        assert_eq!(soundex("Robert"), "R163");
        assert_eq!(levenshtein("kitten", "sitting"), 3);
    }

    #[test]
    fn grammar() {
        let r = grammar_check("i think  i'm ready , lets go the the robot works", Style::Formal);
        assert_eq!(r.text, "I think I'm ready, lets go the robot works.");
        let r = grammar_check("can you send it", Style::Formal);
        assert_eq!(r.text, "Can you send it?");
        let r = grammar_check("Yeah I can be there at 3, bring the new intake.", Style::Casual);
        assert_eq!(r.text, "Yeah I can be there at 3, bring the new intake");
        let r = grammar_check("First. Second one here.", Style::Casual);
        assert_eq!(r.text, "First. Second one here.");
        let r = grammar_check("it costs 1,000 dollars. ok", Style::Casual);
        assert_eq!(r.text, "It costs 1,000 dollars. Ok");
        let r = grammar_check("hello\nnew line here", Style::Formal);
        assert_eq!(r.text, "Hello\nNew line here.");
        let r = grammar_check("we had had enough", Style::Verbatim);
        assert_eq!(r.text, "we had had enough");
    }

    #[test]
    fn search() {
        assert_eq!(search_text("VEX Over Under skills autonomous route.", SearchMode::Strip, &[]), "VEX over under skills autonomous route");
        assert_eq!(search_text("What's the weather in Grand Forks?", SearchMode::Strip, &[]), "what's the weather in grand forks");
        assert_eq!(search_text("Python 3.5 docs, vex.com.", SearchMode::Strip, &[]), "python 3.5 docs vex.com");
        assert_eq!(search_text("Open VEXcode on my iPhone.", SearchMode::Strip, &[]), "open VEXcode on my iPhone");
        assert_eq!(search_text("Grand Forks weather.", SearchMode::StripKeepCase, &[]), "Grand Forks weather");
        assert_eq!(search_text("Ridge robotics.", SearchMode::Strip, &["Ridge".into()]), "Ridge robotics");
        assert_eq!(search_text("Hello.", SearchMode::Off, &[]), "Hello.");
    }

    #[test]
    fn diff_and_rate() {
        let d = diff_words("so um our routine", "Our routine");
        assert_eq!(d, vec![DiffOp::Del("so".into()), DiffOp::Del("um".into()), DiffOp::Del("our".into()), DiffOp::Ins("Our".into()), DiffOp::Eq("routine".into())]);
        assert!((change_rate("a b c d", "a b c d") - 0.0).abs() < 1e-9);
        assert!((change_rate("um a b c", "a b c") - 0.25).abs() < 1e-9);
        assert_eq!(word_count("Hello, world — 42 !"), 3);
    }

    #[test]
    fn llm_gate() {
        // Clean dictation skips the LLM.
        assert!(!needs_llm("Can you pick up milk on the way home?", Style::Casual));
        assert!(!needs_llm("We won the qualification match, but we lost in the semifinals.", Style::Casual));
        assert!(!needs_llm("Thanks for the help today. See you on Tuesday.", Style::Formal));
        assert!(!needs_llm("ok thanks", Style::Casual));
        assert!(!needs_llm("I had had enough of it.", Style::Casual));
        // Disfluent dictation runs it.
        assert!(needs_llm("Um, so I think we should, uh, meet at four.", Style::Casual));
        assert!(needs_llm("Hey can you can you send me the notes?", Style::Casual));
        assert!(needs_llm("Bring the the new intake.", Style::Casual));
        assert!(needs_llm("I'll be there at six, no wait, at seven.", Style::Casual));
        assert!(needs_llm("Yeah, I mean, like, it was pretty good, you know.", Style::Casual));
        assert!(needs_llm("so the robot goes forward and then it turns and then it goes back to the start", Style::Casual));
        assert!(needs_llm("The robot drives forward twenty four inches.", Style::Formal));
        assert!(!needs_llm("The robot drives forward twenty four inches.", Style::Casual));
    }

    #[test]
    fn vocab_suspects() {
        let v = vec!["VEXcode".to_string(), "odometry".to_string()];
        assert!(!vocab_suspect("We use VEXcode for the robot.", &v, &[]));
        assert!(vocab_suspect("We use vex code for odomitry.", &v, &[]));
        assert!(!vocab_suspect("Pick up milk.", &[], &[]));
        assert!(vocab_suspect("the odom a tree works", &[], &["odom a tree".to_string()]));
    }
}
