import { esc, $ } from '../ui.js';
import { countAll, prepareLines, growDonut } from '../motion.js';
import { fmtMinutes } from '../logic.js';

let ctxRef, elRef, range = '30d';
const DONUT = ['#4b8df8', '#5865f2', 'var(--a1)', 'var(--a2)', '#666a8a'];

function lineChart(series) {
  const W = 760, H = 170;
  const n = series.length;
  if (n < 2) series = [0, ...series];
  const mx = Math.max(1, ...series);
  const pts = series.map((d, i) => [(i * W) / (series.length - 1), H - (d / mx) * (H - 12)]);
  // smooth with a simple Catmull-Rom -> Bezier
  let path = `M${pts[0][0].toFixed(1)},${pts[0][1].toFixed(1)}`;
  for (let i = 0; i < pts.length - 1; i++) {
    const p0 = pts[i - 1] || pts[i], p1 = pts[i], p2 = pts[i + 1], p3 = pts[i + 2] || p2;
    const c1 = [p1[0] + (p2[0] - p0[0]) / 6, p1[1] + (p2[1] - p0[1]) / 6];
    const c2 = [p2[0] - (p3[0] - p1[0]) / 6, p2[1] - (p3[1] - p1[1]) / 6];
    path += ` C${c1[0].toFixed(1)},${Math.min(H, c1[1]).toFixed(1)} ${c2[0].toFixed(1)},${Math.min(H, c2[1]).toFixed(1)} ${p2[0].toFixed(1)},${p2[1].toFixed(1)}`;
  }
  const area = `${path} L${W},${H} L0,${H} Z`;
  const last = pts[pts.length - 1];
  return `<svg viewBox="0 0 ${W} ${H + 4}" width="100%" style="overflow:visible;display:block"><defs>
    <linearGradient id="sg" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="var(--a1)" stop-opacity=".32"/><stop offset="1" stop-color="var(--a2)" stop-opacity="0"/></linearGradient>
    <linearGradient id="sl" x1="0" x2="1"><stop offset="0" stop-color="var(--a1)"/><stop offset="1" stop-color="var(--a2)"/></linearGradient></defs>
    ${[0.25, 0.5, 0.75].map((f) => `<line x1="0" x2="${W}" y1="${(H * f).toFixed(0)}" y2="${(H * f).toFixed(0)}" stroke="var(--line)"/>`).join('')}
    <path class="chart-area" d="${area}" fill="url(#sg)"/><path class="chart-line" d="${path}" fill="none" stroke="url(#sl)" stroke-width="3" stroke-linejoin="round" stroke-linecap="round"/>
    <circle cx="${last[0]}" cy="${last[1]}" r="6" fill="var(--a2)" stroke="#fff" stroke-width="2.5" style="animation:pop 500ms var(--spring) 1.2s both;transform-origin:${last[0]}px ${last[1]}px"/></svg>`;
}

function donut(by, total) {
  const r = 54, C = 2 * Math.PI * r;
  let acc = 0;
  const segs = by.map((c, i) => {
    const len = Math.max(0, (C * c.pct) / 100 - 3);
    const s = `<circle class="donut-seg" r="${r}" cx="70" cy="70" fill="none" stroke="${DONUT[i % DONUT.length]}" stroke-width="18" data-dash="${len.toFixed(1)} ${C.toFixed(1)}" data-circ="${C.toFixed(1)}" stroke-dasharray="${len.toFixed(1)} ${C.toFixed(1)}" stroke-dashoffset="${(-C * acc / 100).toFixed(1)}" transform="rotate(-90 70 70)"/>`;
    acc += c.pct; return s;
  }).join('');
  const t = total >= 10000 ? `${(total / 1000).toFixed(1)}k` : total.toLocaleString();
  return `<svg width="140" height="140" style="flex:none"><circle r="${r}" cx="70" cy="70" fill="none" stroke="var(--chip)" stroke-width="18"/>${segs}
    <text x="70" y="66" text-anchor="middle" fill="var(--text)" font-size="20" font-weight="800" font-family="Inter">${t}</text><text x="70" y="86" text-anchor="middle" fill="var(--muted)" font-size="11" font-family="Inter">words</text></svg>`;
}

function heatmap(h) {
  const mx = Math.max(1, ...h);
  // 20 columns (weeks) x 7 rows
  let cols = '';
  for (let w = 0; w < 20; w++) {
    let col = '';
    for (let d = 0; d < 7; d++) {
      const i = w * 7 + d; const v = h[i] || 0;
      const a = v ? 0.18 + 0.75 * Math.min(1, v / mx) : 0;
      col += `<div class="c" style="--i:${w + d};${v ? `background:color-mix(in srgb, var(--a1) ${Math.round(a * 100)}%, transparent)` : ''}" title="${v.toLocaleString()} words"></div>`;
    }
    cols += `<div class="col">${col}</div>`;
  }
  return `<div class="heat">${cols}</div>`;
}

export async function render(el, ctx) {
  ctxRef = ctx; elRef = el;
  const s = await ctx.call('stats', { range });
  const timeSaved = s.time_saved_min >= 90 ? `<span data-count="${(s.time_saved_min / 60).toFixed(1)}" data-dec="1" data-suf=" h">0</span>` : `<span data-count="${Math.round(s.time_saved_min)}" data-suf=" min">0</span>`;
  const kp = [
    ['Total words', `<span data-count="${s.total_words}">0</span>`],
    ['Dictations', `<span data-count="${s.dictations}">0</span>`],
    ['Speaking vs typing', `<span data-count="${Math.round(s.avg_wpm)}">0</span><span class="k" style="font-size:15px"> vs ${Math.round(s.typing_wpm)} WPM</span>`],
    ['Accuracy', `<span data-count="${s.accuracy.toFixed(0)}" data-suf="%">0</span>`],
    ['Time saved', timeSaved],
  ];
  const hours = s.by_hour; const hmx = Math.max(1, ...hours);
  const hb = hours.map((h, i) => `<div><i class="${h >= hmx * 0.75 ? 'hot' : ''}" style="--i:${i};height:${Math.max(3, (h / hmx) * 90).toFixed(0)}px" title="${i}:00 · ${h.toLocaleString()} words"></i></div>`).join('');
  const fmx = Math.max(1, ...s.fillers.map((f) => f.count));
  const fl = s.fillers.length ? s.fillers.map((f, i) => `<div class="hbar"><span style="width:84px" class="ellipsis">“${esc(f.label)}”</span><div class="track"><div class="fill" style="--i:${i};width:${((f.count / fmx) * 100).toFixed(0)}%;background:linear-gradient(90deg,#ff8a5c,#ffcf6b)"></div></div><span class="muted tab-nums" style="width:40px;text-align:right">${f.count.toLocaleString()}</span></div>`).join('') : '<div class="k n mt12">No fillers yet. Nice.</div>';
  const legend = s.by_app.map((c, i) => `<div class="legend-row"><span class="sw" style="background:${DONUT[i % DONUT.length]}"></span><span class="grow ellipsis">${esc(c.label)}</span><span class="muted">${c.pct}%</span></div>`).join('');
  const spmx = Math.max(1, ...s.by_speaker.map((x) => x.words));
  const spk = s.by_speaker.map((x, i) => `<div class="hbar"><span style="width:110px" class="ellipsis">${esc(x.name)}</span><div class="track"><div class="fill" style="--i:${i};width:${((x.words / spmx) * 100).toFixed(0)}%;background:var(--grad)"></div></div><span class="muted tab-nums" style="width:120px;text-align:right">${x.words.toLocaleString()} · ${Math.round(x.wpm)} WPM</span></div>`).join('') || '<div class="k n mt12">Enroll a voice on the Speakers page to see who said what.</div>';
  const rangeLabel = { week: 'last 7 days', '30d': 'last 30 days', year: 'last year', all: 'all time' }[range];
  const todayWords = s.per_day[s.per_day.length - 1] || 0;
  el.innerHTML = `
    <div class="head center"><div class="h2">Stats</div><div class="row" style="gap:6px" id="ranges">${[['week', 'Week'], ['30d', '30 days'], ['year', 'Year'], ['all', 'All time']].map(([v, l]) => `<button class="pillb ${v === range ? 'on' : ''}" data-r="${v}">${l}</button>`).join('')}</div></div>
    <div class="kpis stagger">${kp.map(([a, b], i) => `<div class="card" style="--i:${i}"><div class="k">${a}</div><div class="big">${b}</div></div>`).join('')}</div>
    <div class="stats-a">
      <div class="card"><div class="row" style="justify-content:space-between"><span class="h3">Words per day</span><span class="k">${rangeLabel} · today ${todayWords.toLocaleString()}</span></div><div class="mt16">${lineChart(s.per_day.length > 400 ? s.per_day.slice(-400) : s.per_day)}</div></div>
      <div class="card"><span class="h3">Where your words go</span><div class="row mt12" style="gap:18px">${donut(s.by_app, s.total_words)}<div class="grow">${legend || '<div class="k n">No dictations yet</div>'}</div></div></div>
    </div>
    <div class="stats-b">
      <div class="card"><div class="row" style="justify-content:space-between"><span class="h3">Streak</span><span class="k grad" style="font-weight:800">${s.streak} day${s.streak === 1 ? '' : 's'} · best ${s.best_streak}</span></div>${heatmap(s.heatmap)}</div>
      <div class="card"><span class="h3">When you talk</span><div class="hours">${hb}</div><div class="row k mt8" style="justify-content:space-between"><span>12a</span><span>6a</span><span>12p</span><span>6p</span><span>11p</span></div></div>
      <div class="card"><div class="row" style="justify-content:space-between"><span class="h3">Fillers Halo cleaned up</span><span class="k">${s.fillers_total.toLocaleString()}</span></div>${fl}</div>
    </div>
    <div class="stats-c">
      <div class="card"><span class="h3">Your top words</span><div class="words-cloud stagger-appear">${s.top_words.map((w, i) => `<span class="pillb" style="--i:${i};font-size:${12 + Math.round((w.count / Math.max(1, s.top_words[0]?.count)) * 5)}px">${esc(w.label)} <span class="muted">${w.count.toLocaleString()}</span></span>`).join('') || '<span class="k n">Nothing yet</span>'}</div></div>
      <div class="card"><span class="h3">By speaker</span>${spk}</div>
    </div>
    <div class="k n mt16">Accuracy is ${s.accuracy_source === 'edits' ? 'based on the words you corrected after Halo typed them' : 'how much of what you said Halo kept as-is (edit dictations in History to make it reflect your own corrections)'}. Time saved compares typing at ${Math.round(s.typing_wpm)} WPM with how long you spoke plus processing.</div>`;
  prepareLines(el);
  growDonut(el);
  countAll(el);
  $('#ranges', el).addEventListener('click', (e) => { const b = e.target.closest('[data-r]'); if (!b || b.dataset.r === range) return; range = b.dataset.r; render(el, ctx); });
}

export function onEvent(name) {
  if (name === 'dictation' && elRef?.isConnected) render(elRef, ctxRef);
}
export function destroy() { elRef = null; }
