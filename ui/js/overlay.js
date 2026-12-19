// The Halo pill overlay. A full-work-area transparent window; this script
// draws the pill, docks it to an edge, and animates every change with springs.
//
// Drag between edges: lift -> squeeze -> 64px orb follows the cursor (ghost
// trail, nearest edge glows) -> release -> glide to the edge -> stretch with
// overshoot (separate width/height springs) -> settle, contents cascade in.
import { call, on, isTauri } from './api.js';
import { spring, installSpringEasings, setReducedMotion, motion } from './motion.js';
import { nearestEdge, pillRect, edgePos, fmtMs } from './logic.js';

const pill = document.getElementById('pill');
const inner = document.getElementById('inner');
const bubble = document.getElementById('bubble');
const glow = document.getElementById('edgeglow');
const ghosts = [...document.querySelectorAll('.ghost')];
const MIC = (c) => `<svg viewBox="0 0 24 24" fill="none" stroke="${c}" stroke-width="2.4" stroke-linecap="round"><rect x="9" y="3" width="6" height="11" rx="3" fill="${c}"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3"/></svg>`;
const CHECK = '<svg viewBox="0 0 24 24" fill="none" stroke="#0b0d1a" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" width="18" height="18"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg>';
const SEARCH = '<svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.8" stroke-linecap="round"><circle cx="11" cy="11" r="6.5"/><path d="M20 20l-4-4"/></svg>';
const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

const S = {
  phase: 'idle', edge: 'bottom', pos: 0.5, showIdle: true, locked: false, hotkey: 'Right Alt',
  target: null, latched: false, partial: '', prevPartial: '', speaker: null, stages: {}, result: null, error: null,
  levels: [], t0: 0, timer: 0, hideTimer: 0, drag: null, orb: false,
};
const NBARS_H = 26, NBARS_V = 22;
const vertical = () => S.edge === 'left' || S.edge === 'right';

// ---------------------------------------------------------------- geometry springs
let frame = 0;
const schedule = () => { if (!frame) frame = requestAnimationFrame(apply); };
const X = spring(0, { stiffness: 320, damping: 30, onUpdate: schedule });
const Y = spring(0, { stiffness: 320, damping: 30, onUpdate: schedule });
const Wd = spring(92, { stiffness: 340, damping: 30, onUpdate: schedule });
const Ht = spring(30, { stiffness: 340, damping: 30, onUpdate: schedule });
const Sc = spring(1, { stiffness: 420, damping: 26, onUpdate: schedule });
const ghostSprings = ghosts.map((g, i) => ({ x: spring(0, { stiffness: 150 - i * 35, damping: 18, onUpdate: schedule }), y: spring(0, { stiffness: 150 - i * 35, damping: 18, onUpdate: schedule }) }));

let lastHit = '';
function apply() {
  frame = 0;
  const x = X.value, y = Y.value, w = Math.max(8, Wd.value), h = Math.max(8, Ht.value);
  pill.style.width = `${w}px`;
  pill.style.height = `${h}px`;
  pill.style.borderRadius = `${Math.min(w, h) / 2}px`;
  pill.style.transform = `translate(${x}px, ${y}px) scale(${Sc.value})`;
  ghosts.forEach((g, i) => { g.style.transform = `translate(${ghostSprings[i].x.value}px, ${ghostSprings[i].y.value}px) scale(${1 - i * 0.18})`; });
  placeBubble(x, y, w, h);
  const hit = [x - 6, y - 6, w + 12, h + 12].map((v) => Math.round(v)).join(',') + (interactive() ? 1 : 0);
  if (hit !== lastHit) { lastHit = hit; reportHit(); }
}
let hitTimer = 0;
function reportHit() {
  clearTimeout(hitTimer);
  hitTimer = setTimeout(() => {
    const [x, y, w, h] = [X.value - 6, Y.value - 6, Wd.value + 12, Ht.value + 12];
    call('overlay_hitbox', { x, y, w, h, interactive: interactive() }).catch(() => {});
  }, 40);
}
const interactive = () => !S.locked && !pill.classList.contains('hidden');

function sizeFor() {
  const v = vertical();
  if (S.phase === 'idle') return v ? { w: 30, h: 92 } : { w: 92, h: 30 };
  if (v) return { w: 58, h: 280 };
  return { w: Math.max(120, inner.scrollWidth + 2), h: 58 };
}

function dock({ immediate = false, overshoot = false } = {}) {
  const size = sizeFor();
  const r = pillRect(S.edge, S.pos, innerWidth, innerHeight, size, 14);
  const o = immediate ? { immediate: true } : overshoot ? { stiffness: 190, damping: 12 } : {};
  X.set(r.x, immediate ? o : { stiffness: 320, damping: 30 });
  Y.set(r.y, immediate ? o : { stiffness: 320, damping: 30 });
  // Width and height get their own springs so a stretch overshoots in one axis.
  const long = vertical() ? Ht : Wd, short = vertical() ? Wd : Ht;
  long.set(vertical() ? r.h : r.w, immediate ? o : overshoot ? { stiffness: 170, damping: 11 } : { stiffness: 340, damping: 30 });
  short.set(vertical() ? r.w : r.h, immediate ? o : overshoot ? { stiffness: 260, damping: 16 } : { stiffness: 340, damping: 30 });
}

// ---------------------------------------------------------------- content
function bars(n) { return Array.from({ length: n }, () => '<i></i>').join(''); }
function timerText() { const s = Math.floor((performance.now() - S.t0) / 1000); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`; }
function badgeFor(t) {
  if (!t) return '';
  if (t.kind === 'search' || t.kind === 'address_bar') return `<span class="badge search">${SEARCH}Search · no punctuation</span>`;
  if (t.app === 'Google Docs' || t.app === 'Google Sheets' || t.app === 'Google Slides') return `<span class="badge docs"><span class="docs-ic"></span>${esc(t.app)}</span>`;
  return '';
}
function chip(sp) {
  if (!sp) return '';
  return `<span class="chip"><span class="av" style="background:linear-gradient(135deg, ${sp.color || '#ffcf6b'}, #ff8a5c)">${esc((sp.name || '?')[0].toUpperCase())}</span>${esc(sp.name)}${sp.known && sp.confidence ? ` · ${sp.confidence}%` : ''}</span>`;
}
function stagesHtml() {
  const names = [['transcribe', 'Transcribe'], ['clean', 'Clean'], ['check', 'Check']];
  return `<div class="stages">${names.map(([k, l], i) => `${i ? '<span class="sep"></span>' : ''}<span class="stage ${S.stages[k] || ''}"><span class="s"></span><span>${l}</span></span>`).join('')}</div>`;
}
function wordsHtml() {
  const t = S.partial;
  const prev = S.prevPartial;
  let common = 0;
  while (common < prev.length && common < t.length && prev[common] === t[common]) common++;
  const cut = t.lastIndexOf(' ', common) + 1;
  return `<span>${esc(t.slice(Math.max(0, cut - 80), cut))}<span class="new">${esc(t.slice(cut))}</span></span>`;
}

function render() {
  const v = vertical();
  pill.classList.toggle('v', v);
  pill.classList.toggle('idle', S.phase === 'idle');
  pill.classList.toggle('hidden', S.phase === 'idle' && !S.showIdle);
  pill.classList.toggle('glow', S.phase === 'listening');
  pill.classList.toggle('polish', S.phase === 'polishing');
  pill.classList.toggle('err', S.phase === 'error');
  let html = '', bub = '';
  const k = (s, i) => s.replace(/^<(\w+)/, `<$1 style="--i:${i}"`);
  if (S.phase === 'idle') {
    html = v ? `<span class="idle-dot"></span><span class="idle-bars">${bars(4)}</span>` : `<span class="idle-dot"></span><span class="idle-bars">${bars(5)}</span>`;
  } else if (S.phase === 'listening') {
    const hasWords = !!S.partial;
    if (v) {
      html = [`<div class="mic">${MIC('#0b0d1a')}</div>`, `<div class="wave" id="wave">${bars(NBARS_V)}</div>`, `<span class="t" id="timer">${timerText()}</span>`, S.speaker ? `<span class="av" style="width:26px;height:26px;background:linear-gradient(135deg, ${S.speaker.color || '#ffcf6b'}, #ff8a5c)">${esc(S.speaker.name[0])}</span>` : ''].filter(Boolean).map(k).join('');
      bub = hasWords ? `…${esc(S.partial.slice(-42))}` : S.target && badgeFor(S.target) ? (S.target.kind === 'search' || S.target.kind === 'address_bar' ? 'Search box · no punctuation' : S.target.app) : S.latched ? 'Hands-free · press again to stop' : '';
    } else if (hasWords) {
      html = [`<div class="mic">${MIC('#0b0d1a')}</div>`, `<div class="words" id="words">${wordsHtml()}</div>`, chip(S.speaker)].filter(Boolean).map(k).join('');
    } else {
      html = [`<div class="mic">${MIC('#0b0d1a')}</div>`, `<div class="wave" id="wave">${bars(NBARS_H)}</div>`, badgeFor(S.target) || `<span class="t" id="timer">${timerText()}</span>`, S.latched ? '<span class="badge lock">hands-free</span>' : '', chip(S.speaker)].filter(Boolean).map(k).join('');
    }
  } else if (S.phase === 'polishing') {
    html = [`<div class="mic dim ${v ? 'small' : ''}">${MIC('currentColor')}</div>`, stagesHtml()].map(k).join('');
    if (v) bub = S.stages.check === 'active' ? 'Checking punctuation…' : S.stages.clean === 'active' ? 'Cleaning up…' : 'Transcribing…';
  } else if (S.phase === 'inserted') {
    const r = S.result || {};
    const search = r.kind === 'search' || r.kind === 'address_bar';
    const docs = /^Google (Docs|Sheets|Slides)$/.test(r.app || '');
    const badge = search ? `<span class="badge search">${SEARCH}${esc(r.app)} search</span>` : docs ? `<span class="badge docs"><span class="docs-ic"></span>${esc(r.app)}</span>` : r.app ? `<span class="badge app">${esc(r.app)}</span>` : '';
    const meta = `${r.words ?? 0} word${r.words === 1 ? '' : 's'}${r.ms ? ` · ${fmtMs(r.ms)}` : ''}`;
    if (v) { html = [`<div class="mic ok">${CHECK}</div>`, `<span class="t">${r.words ?? ''}</span>`].map(k).join(''); bub = `Inserted · ${r.app || ''} · ${meta}`; }
    else html = [`<div class="mic ok">${CHECK}</div>`, '<span class="label">Inserted</span>', badge, `<span class="meta">${esc(meta)}</span>`].filter(Boolean).map(k).join('');
  } else if (S.phase === 'error') {
    const e = S.error || {};
    if (v) { html = [`<div class="mic bad">!</div>`].map(k).join(''); bub = `${e.reason}${e.detail ? ' · ' + e.detail : ''}`; }
    else html = [e.soft ? '' : '<span class="chev">‹‹</span>', '<div class="mic bad">!</div>', `<span class="label">${esc(e.reason)}</span>`, e.detail ? `<span class="errtxt">${esc(e.detail)}</span>` : '', e.soft ? '' : '<span class="chev">››</span>'].filter(Boolean).map(k).join('');
  }
  inner.innerHTML = html;
  bubble.innerHTML = bub;
  bubble.classList.toggle('on', !!bub && v);
  paintLevels();
}

function placeBubble(x, y, w, h) {
  if (!vertical()) return;
  const bw = bubble.offsetWidth || 200;
  const top = y + h * 0.42;
  const left = S.edge === 'left' ? x + w + 12 : x - 12 - bw;
  bubble.style.transform = `translate(${left}px, ${top}px)`;
}

// ---------------------------------------------------------------- levels
function paintLevels() {
  const wave = document.getElementById('wave');
  const lv = S.levels;
  const cur = lv.length ? lv[lv.length - 1] : 0;
  pill.style.setProperty('--lvl', cur.toFixed(3));
  if (!wave) return;
  const n = wave.children.length;
  const v = vertical();
  for (let i = 0; i < n; i++) {
    const env = Math.pow(Math.sin((Math.PI * (i + 0.5)) / n), 0.8);
    const sample = lv[Math.max(0, lv.length - 1 - Math.abs(i - Math.floor(n / 2)))] ?? 0;
    const jitter = 0.55 + 0.45 * Math.abs(Math.sin(i * 12.9898 + lv.length * 0.7));
    const size = 4 + (v ? 24 : 26) * env * sample * jitter;
    wave.children[i].style[v ? 'width' : 'height'] = `${size.toFixed(1)}px`;
  }
}

// ---------------------------------------------------------------- phases
function setPhase(phase, extra = {}) {
  clearTimeout(S.hideTimer);
  const prevPhase = S.phase;
  Object.assign(S, extra, { phase });
  if (phase === 'listening' && prevPhase !== 'listening') { S.t0 = performance.now(); S.partial = ''; S.prevPartial = ''; S.speaker = null; S.levels = []; S.stages = {}; }
  if (phase === 'polishing') S.stages = { transcribe: 'active' };
  render();
  dock({ overshoot: prevPhase === 'idle' && phase !== 'idle' });
  if (phase !== 'idle' && prevPhase === 'idle') { Sc.jump(0.96); Sc.set(1, { stiffness: 380, damping: 20 }); }
  if (phase === 'error') { pill.classList.remove('shake'); void pill.offsetWidth; pill.classList.add('shake'); }
  if (phase === 'inserted') S.hideTimer = setTimeout(() => setPhase('idle'), 1900);
  if (phase === 'error') S.hideTimer = setTimeout(() => setPhase('idle'), S.error?.soft ? 1700 : 3600);
  clearInterval(S.timer);
  if (phase === 'listening') S.timer = setInterval(() => { const t = document.getElementById('timer'); if (t) t.textContent = timerText(); }, 250);
}

on('halo://state', (s) => {
  if (s.phase === 'listening') setPhase('listening', { target: s.target || S.target, latched: !!s.latched });
  else if (s.phase === 'polishing') setPhase('polishing');
  else if (s.phase === 'inserted') setPhase('inserted', { result: s });
  else if (s.phase === 'error') setPhase('error', { error: s });
  else setPhase('idle');
});
on('halo://level', (v) => {
  S.levels.push(Math.max(0, Math.min(1, v)));
  if (S.levels.length > 64) S.levels.shift();
  if (S.phase === 'listening') paintLevels();
});
on('halo://partial', (p) => {
  if (S.phase !== 'listening') return;
  S.prevPartial = S.partial; S.partial = p.text || '';
  const w = document.getElementById('words');
  if (w && !vertical()) { w.innerHTML = wordsHtml(); dock(); return; }
  render(); dock();
});
on('halo://speaker', (sp) => { if (S.phase !== 'listening') return; S.speaker = sp; render(); dock(); });
on('halo://stage', (st) => {
  if (S.phase !== 'polishing') return;
  const map = { transcribe: 'transcribe', clean: 'clean', check: 'check' };
  const k = map[st.stage]; if (!k) return;
  S.stages[k] = st.status === 'active' ? 'active' : st.status === 'skipped' ? 'skipped' : 'done';
  if (k === 'transcribe' && st.status === 'done') S.stages.clean = S.stages.clean || 'active';
  render();
});
on('halo://settings', (s) => applySettings(s, true));

// ---------------------------------------------------------------- dragging
const ZONE = 80;
function edgeDist(edge, x, y) { return { left: x, right: innerWidth - x, top: y, bottom: innerHeight - y }[edge]; }

pill.addEventListener('pointerdown', (e) => {
  if (S.locked || e.button !== 0) return;
  pill.setPointerCapture(e.pointerId);
  S.drag = { sx: e.clientX, sy: e.clientY, ox: e.clientX - X.value, oy: e.clientY - Y.value, moved: false, mode: 'slide' };
  call('overlay_drag', { active: true }).catch(() => {});
  pill.classList.add('lifted');
  Sc.set(1.04, { stiffness: 500, damping: 24 });
});

pill.addEventListener('pointermove', (e) => {
  const d = S.drag; if (!d) return;
  const dx = e.clientX - d.sx, dy = e.clientY - d.sy;
  if (!d.moved && Math.hypot(dx, dy) < 5) return;
  d.moved = true;
  const away = edgeDist(S.edge, e.clientX, e.clientY) > ZONE + (vertical() ? Wd.value : Ht.value);
  if (d.mode === 'slide' && away) enterOrb(e);
  if (d.mode === 'slide') {
    // Sliding along the same edge: no morph, just follow along it.
    S.pos = edgePos(S.edge, e.clientX - d.ox + Wd.value / 2, e.clientY - d.oy + Ht.value / 2, innerWidth, innerHeight);
    dock({ immediate: false });
  } else {
    const tx = e.clientX - 32, ty = e.clientY - 32;
    X.set(tx, { stiffness: 700, damping: 40 }); Y.set(ty, { stiffness: 700, damping: 40 });
    ghostSprings.forEach((g) => { g.x.set(tx); g.y.set(ty); });
    showEdgeGlow(nearestEdge(e.clientX, e.clientY, innerWidth, innerHeight));
  }
});

function enterOrb(e) {
  S.drag.mode = 'orb';
  inner.classList.add('fade');
  setTimeout(() => { if (S.drag?.mode === 'orb') pill.classList.add('orbmode'); }, motion.reduced ? 0 : 110);
  bubble.classList.remove('on');
  // Squeeze toward a short pill, then collapse into a 64px orb.
  Wd.set(vertical() ? 52 : 170, { stiffness: 420, damping: 30 });
  Ht.set(vertical() ? 170 : 52, { stiffness: 420, damping: 30 });
  setTimeout(() => { if (S.drag?.mode === 'orb') { Wd.set(64, { stiffness: 380, damping: 26 }); Ht.set(64, { stiffness: 380, damping: 26 }); } }, motion.reduced ? 0 : 120);
  ghostSprings.forEach((g) => { g.x.jump(X.value); g.y.jump(Y.value); });
  ghosts.forEach((g) => g.classList.add('on'));
}

function showEdgeGlow(edge) {
  const t = 4, inset = 40;
  const v = edge === 'left' || edge === 'right';
  glow.classList.toggle('vert', v);
  glow.style.left = `${edge === 'right' ? innerWidth - t : edge === 'left' ? 0 : inset}px`;
  glow.style.top = `${edge === 'bottom' ? innerHeight - t : edge === 'top' ? 0 : inset}px`;
  glow.style.width = `${v ? t : innerWidth - inset * 2}px`;
  glow.style.height = `${v ? innerHeight - inset * 2 : t}px`;
  glow.classList.add('on');
}

function endDrag(e) {
  const d = S.drag; if (!d) return;
  S.drag = null;
  pill.classList.remove('lifted');
  Sc.set(1, { stiffness: 420, damping: 22 });
  call('overlay_drag', { active: false }).catch(() => {});
  if (!d.moved) { call('dictate_toggle').catch(() => {}); return; }
  if (d.mode === 'orb') {
    const cx = e.clientX, cy = e.clientY;
    const edge = nearestEdge(cx, cy, innerWidth, innerHeight);
    const pos = edgePos(edge, cx, cy, innerWidth, innerHeight);
    const changed = (edge === 'left' || edge === 'right') !== vertical();
    S.edge = edge; S.pos = pos;
    ghosts.forEach((g) => g.classList.remove('on'));
    // Glide the orb to the edge, then stretch into the docked shape.
    if (changed) render();
    const target = pillRect(edge, pos, innerWidth, innerHeight, { w: 64, h: 64 }, 14);
    X.set(target.x, { stiffness: 260, damping: 24 }); Y.set(target.y, { stiffness: 260, damping: 24 });
    setTimeout(() => {
      pill.classList.remove('orbmode');
      inner.classList.remove('fade');
      render();
      dock({ overshoot: true });
      glow.classList.remove('on');
    }, motion.reduced ? 0 : 260);
  } else {
    dock();
  }
  call('overlay_save_pos', { edge: S.edge, pos: S.pos }).catch(() => {});
}
pill.addEventListener('pointerup', endDrag);
pill.addEventListener('pointercancel', endDrag);
pill.title = '';

// ---------------------------------------------------------------- settings & boot
function applySettings(s, animate) {
  const theme = s.theme === 'system' ? (matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark') : s.theme;
  document.documentElement.dataset.theme = theme || 'dark';
  document.documentElement.dataset.accent = s.accent || 'aurora';
  setReducedMotion(!!s.reduce_motion);
  S.showIdle = s.pill_idle !== false;
  S.locked = !!s.pill_locked;
  S.hotkey = s.hotkey_label || S.hotkey;
  const moved = s.pill_edge && (s.pill_edge !== S.edge || Math.abs((s.pill_pos ?? S.pos) - S.pos) > 0.001);
  if (s.pill_edge) S.edge = s.pill_edge;
  if (s.pill_pos != null) S.pos = s.pill_pos;
  render();
  if (!S.drag) dock({ immediate: !animate, overshoot: animate && moved });
}

addEventListener('resize', () => dock({ immediate: true }));

async function boot() {
  installSpringEasings();
  const s = await call('settings_get');
  applySettings(s, false);
  if (!isTauri) demoSetup();
}

// ---------------------------------------------------------------- design preview (browser only)
function demoSetup() {
  document.body.classList.add('demo-bg');
  const q = new URLSearchParams(location.search);
  if (q.get('wins') !== '0') {
    const w = innerWidth, h = innerHeight;
    const lines = (n) => Array.from({ length: n }, (_, i) => `<i style="top:${56 + i * 20}px;width:${50 + ((i * 37) % 30)}%"></i>`).join('');
    document.body.insertAdjacentHTML('afterbegin', `<div class="demo-win" style="left:${w * 0.08}px;top:${h * 0.1}px;width:${w * 0.5}px;height:${h * 0.62}px">${lines(4)}</div><div class="demo-win" style="left:${w * 0.52}px;top:${h * 0.22}px;width:${w * 0.38}px;height:${h * 0.5}px">${lines(2)}</div>`);
  }
  if (q.get('edge')) { S.edge = q.get('edge'); S.pos = +(q.get('pos') || 0.5); dock({ immediate: true }); }
  const demo = q.get('demo');
  if (demo) setTimeout(() => window.__demo(demo), 250);
}
window.__demo = (name) => {
  const emit = window.__haloMock?.emit; if (!emit) return;
  let t = 0;
  clearInterval(window.__lv);
  window.__lv = setInterval(() => { t += 0.033; emit('halo://level', Math.max(0, 0.5 + 0.4 * Math.sin(t * 6.3) * Math.sin(t * 1.7) + 0.1 * Math.sin(t * 23))); }, 33);
  const target = name === 'search' ? { kind: 'search', app: 'Chrome' } : name === 'docs' ? { kind: 'rich', app: 'Google Docs' } : { kind: 'text', app: 'Notepad' };
  emit('halo://state', { phase: 'listening', target, latched: false });
  if (name === 'speaking') {
    emit('halo://partial', { text: 'Our autonomous we should turn ninety degrees' });
    emit('halo://speaker', { name: 'Daniel', color: '#ffcf6b', confidence: 94, known: true });
  }
  if (name === 'polishing') {
    clearInterval(window.__lv);
    emit('halo://state', { phase: 'polishing' });
    emit('halo://stage', { stage: 'transcribe', status: 'done', ms: 180 });
    emit('halo://stage', { stage: 'clean', status: 'active' });
  }
  if (name === 'inserted') { clearInterval(window.__lv); emit('halo://state', { phase: 'inserted', app: 'Google Docs', kind: 'rich', words: 42, ms: 1100 }); clearTimeout(S.hideTimer); }
  if (name === 'error') { clearInterval(window.__lv); emit('halo://state', { phase: 'error', reason: 'No text box selected', detail: 'Copied to clipboard instead' }); clearTimeout(S.hideTimer); }
  if (name === 'idle') { clearInterval(window.__lv); emit('halo://state', { phase: 'idle' }); }
};
window.__pillState = S;
window.__pillDrag = { enterOrb: () => { S.drag = { sx: 0, sy: 0, ox: 0, oy: 0, moved: true, mode: 'slide' }; enterOrb(); }, glow: showEdgeGlow, X, Y };

boot();
