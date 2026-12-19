// Pure UI logic shared by pages, the mock backend and scripts/test-ui.mjs.
// Mirrors halo-core where the UI needs the same math (stats for the mock,
// word diff for the history view).

export const STOP = new Set(('the a an and or but to of in on at for with is are was were be it its i you we they he she that this so my me your our do dont im ill can will just if then there have has had not no yes yeah as by from up out about what when how all get got like um uh also would could should them their us been into than').split(' '));
export const FILLERS = new Set(['um', 'umm', 'uh', 'uhh', 'uhm', 'er', 'erm', 'hmm', 'mm', 'mhm', 'ah']);

export const norm = (w) => w.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '');
export const wordCount = (s) => (s || '').split(/\s+/).filter((t) => /[\p{L}\p{N}]/u.test(t)).length;

/** Word-level LCS diff: [{op:'eq'|'del'|'ins', w}] */
export function diffWords(a, b) {
  const A = (a || '').split(/\s+/).filter(Boolean);
  const B = (b || '').split(/\s+/).filter(Boolean);
  const n = A.length, m = B.length;
  const dp = Array.from({ length: n + 1 }, () => new Uint32Array(m + 1));
  for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--) dp[i][j] = A[i] === B[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
  const out = [];
  let i = 0, j = 0;
  while (i < n && j < m) {
    if (A[i] === B[j]) { out.push({ op: 'eq', w: A[i] }); i++; j++; }
    else if (dp[i + 1][j] >= dp[i][j + 1]) out.push({ op: 'del', w: A[i++] });
    else out.push({ op: 'ins', w: B[j++] });
  }
  while (i < n) out.push({ op: 'del', w: A[i++] });
  while (j < m) out.push({ op: 'ins', w: B[j++] });
  return out;
}

/** Count fixes (replacements/insertions) and removed fillers in a diff. */
export function diffSummary(ops) {
  let fixes = 0, fillers = 0, removed = 0;
  for (const o of ops) {
    if (o.op === 'ins') fixes++;
    if (o.op === 'del') { removed++; if (FILLERS.has(norm(o.w)) || norm(o.w) === 'like') fillers++; }
  }
  return { fixes, fillers, removed };
}

export const DAY = 86400000;
export function localDay(ts) {
  const d = new Date(ts);
  return Math.floor((ts - d.getTimezoneOffset() * 60000) / DAY);
}
export const weekday = (day) => (((day + 3) % 7) + 7) % 7; // 0 = Monday

function pct(map, top) {
  const total = [...map.values()].reduce((a, b) => a + b, 0);
  const sorted = [...map.entries()].sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1));
  const out = sorted.slice(0, top).map(([label, count]) => ({ label, count, pct: 0 }));
  const other = sorted.slice(top).reduce((a, [, c]) => a + c, 0);
  if (other > 0) out.push({ label: 'Other', count: other, pct: 0 });
  out.forEach((c) => (c.pct = total ? Math.round((c.count * 1000) / total) / 10 : 0));
  return out;
}

/** JS twin of halo_core::stats::compute (used by the mock backend). */
export function computeStats(rows, today, rangeDays, typingWpm) {
  const s = { total_words: 0, dictations: 0, speaking_minutes: 0, avg_wpm: 0, typing_wpm: typingWpm, time_saved_min: 0, accuracy: 0, accuracy_source: 'cleanup', streak: 0, best_streak: 0, heatmap: [], heatmap_start: today - 139, per_day: [], per_day_start: 0, by_app: [], by_hour: Array(24).fill(0), fillers_total: 0, fillers: [], top_words: [], by_speaker: [], today_words: 0, today_dictations: 0, today_time_saved_min: 0, avg_words_per_day: 0, week: Array(7).fill(0), week_total: 0, wpm_7d: 0 };
  const from = rangeDays ? today - rangeDays + 1 : null;
  const sel = rows.filter((r) => (from == null || r.day >= from) && r.day <= today);
  const saved = (r) => r.words / Math.max(1, typingWpm) - (r.duration_ms + r.total_ms) / 60000;
  let speakMs = 0, wpmWords = 0, editW = 0, editT = 0, ch = 0;
  const apps = new Map(), fill = new Map(), top = new Map(), spk = new Map();
  for (const r of sel) {
    s.total_words += r.words; s.dictations++;
    if (r.words > 0 && r.duration_ms > 300) { speakMs += r.duration_ms; wpmWords += r.words; }
    s.time_saved_min += saved(r);
    apps.set(r.app, (apps.get(r.app) || 0) + r.words);
    s.by_hour[Math.min(23, r.hour)] += r.words;
    for (const f of r.fillers) { fill.set(f, (fill.get(f) || 0) + 1); s.fillers_total++; }
    for (const w of r.final_text.split(/\s+/)) { const n = norm(w); if (n.length >= 3 && !STOP.has(n) && !/^\d+$/.test(n)) top.set(n, (top.get(n) || 0) + 1); }
    const k = r.speaker || 'Unknown'; const e = spk.get(k) || [0, 0, 0]; e[0] += r.words; e[1]++; e[2] += r.duration_ms; spk.set(k, e);
    if (r.edited_words != null) { editW += r.edited_words; editT += r.words; }
    ch += r.change_rate;
  }
  s.time_saved_min = Math.max(0, s.time_saved_min);
  s.speaking_minutes = speakMs / 60000;
  s.avg_wpm = speakMs ? wpmWords / (speakMs / 60000) : 0;
  if (editT >= 50) { s.accuracy = Math.max(0, 100 * (1 - editW / editT)); s.accuracy_source = 'edits'; }
  else s.accuracy = sel.length ? Math.max(0, 100 * (1 - ch / sel.length)) : 0;
  s.by_app = pct(apps, 4);
  s.fillers = pct(fill, 6).filter((c) => c.label !== 'Other');
  s.top_words = pct(top, 12).filter((c) => c.label !== 'Other');
  s.by_speaker = [...spk.entries()].map(([name, [w, d, ms]]) => ({ name, words: w, dictations: d, wpm: ms ? w / (ms / 60000) : 0 })).sort((a, b) => b.words - a.words);
  const first = rows.length ? Math.min(...rows.map((r) => r.day)) : today;
  const start = Math.min(today, from ?? Math.max(first, today - 365 * 3));
  s.per_day = Array(today - start + 1).fill(0); s.per_day_start = start;
  const all = new Map();
  for (const r of rows) { all.set(r.day, (all.get(r.day) || 0) + r.words); if (r.day >= start && r.day <= today) s.per_day[r.day - start] += r.words; }
  for (let d = today - 139; d <= today; d++) s.heatmap.push(all.get(d) || 0);
  const active = [...all.entries()].filter(([d, w]) => w > 0 && d <= today).map(([d]) => d).sort((a, b) => a - b);
  let run = 0, prev = null;
  for (const d of active) { run = prev !== null && d === prev + 1 ? run + 1 : 1; s.best_streak = Math.max(s.best_streak, run); prev = d; }
  const set = new Set(active); let d = set.has(today) ? today : today - 1;
  while (set.has(d)) { s.streak++; d--; }
  const monday = today - weekday(today); let w7 = [0, 0];
  for (const r of rows) {
    if (r.day === today) { s.today_words += r.words; s.today_dictations++; s.today_time_saved_min += saved(r); }
    if (r.day > today - 7 && r.day <= today && r.words > 0 && r.duration_ms > 300) { w7[0] += r.words; w7[1] += r.duration_ms; }
    if (r.day >= monday && r.day <= today) s.week[r.day - monday] += r.words;
  }
  s.today_time_saved_min = Math.max(0, s.today_time_saved_min);
  s.week_total = s.week.reduce((a, b) => a + b, 0);
  s.wpm_7d = w7[1] ? w7[0] / (w7[1] / 60000) : 0;
  const prevDays = []; for (let x = today - 30; x < today; x++) { const v = all.get(x); if (v) prevDays.push(v); }
  s.avg_words_per_day = prevDays.length ? prevDays.reduce((a, b) => a + b, 0) / prevDays.length : 0;
  return s;
}

/** "23 min", "1.4 h" */
export function fmtMinutes(m) {
  if (!isFinite(m) || m <= 0) return '0 min';
  if (m < 1) return `${Math.round(m * 60)} s`;
  if (m < 90) return `${Math.round(m)} min`;
  return `${(m / 60).toFixed(1)} h`;
}

export function fmtBytes(b) {
  if (b >= 1e9) return `${(b / 1e9).toFixed(2)} GB`;
  if (b >= 1e6) return `${Math.round(b / 1e6)} MB`;
  if (b >= 1e3) return `${Math.round(b / 1e3)} KB`;
  return `${b} B`;
}

export function fmtMs(ms) {
  if (ms == null) return '—';
  if (ms < 1000) return `${Math.round(ms)} ms`;
  return `${(ms / 1000).toFixed(1)} s`;
}

/** Edge docking geometry for the pill: nearest edge to a point; corners go to the closer edge. */
export function nearestEdge(x, y, W, H) {
  const d = { left: x, right: W - x, top: y, bottom: H - y };
  return Object.entries(d).sort((a, b) => a[1] - b[1])[0][0];
}

/** Pill rect for an edge + position along it (0..1). */
export function pillRect(edge, pos, W, H, size, margin = 14) {
  const horizontal = edge === 'top' || edge === 'bottom';
  const w = size.w, h = size.h;
  if (horizontal) {
    const x = Math.max(margin, Math.min(W - w - margin, pos * W - w / 2));
    return { x, y: edge === 'top' ? margin : H - h - margin, w, h };
  }
  const y = Math.max(margin, Math.min(H - h - margin, pos * H - h / 2));
  return { x: edge === 'left' ? margin : W - w - margin, y, w, h };
}

/** Position along an edge (0..1) for a point. */
export function edgePos(edge, x, y, W, H) {
  return edge === 'top' || edge === 'bottom' ? Math.min(1, Math.max(0, x / W)) : Math.min(1, Math.max(0, y / H));
}
