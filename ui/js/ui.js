// Small UI helpers: escaping, icons, app badges, menus, sheets, toasts,
// segmented controls (with a sliding thumb) and toggles.
import { diffWords } from './logic.js';

export const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
export const $ = (sel, root = document) => root.querySelector(sel);
export const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];

const P = {
  Home: '<path d="M3 11l9-7 9 7v9a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z"/>',
  History: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>',
  Stats: '<path d="M4 20V10M10 20V4M16 20v-7M22 20H2"/>',
  Speakers: '<circle cx="9" cy="8" r="3.5"/><path d="M2.5 20a6.5 6.5 0 0 1 13 0M16 4.5a3.5 3.5 0 0 1 0 7M18 14a5.5 5.5 0 0 1 3.5 6"/>',
  Dictionary: '<path d="M5 4h11a3 3 0 0 1 3 3v13H8a3 3 0 0 1-3-3z"/><path d="M5 17a3 3 0 0 1 3-3h11"/>',
  Models: '<path d="M12 3l9 5-9 5-9-5z"/><path d="M3 13l9 5 9-5"/>',
  Settings: '<circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1"/>',
  search: '<circle cx="11" cy="11" r="6.5"/><path d="M20 20l-4-4"/>',
  copy: '<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2"/>',
  insert: '<path d="M4 12h12M12 6l6 6-6 6"/><path d="M20 4v16"/>',
  sparkle: '<path d="M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8z"/>',
  play: '<path d="M7 4l13 8-13 8z"/>',
  edit: '<path d="M4 20h4L19 9l-4-4L4 16z"/>',
  trash: '<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13"/>',
  x: '<path d="M6 6l12 12M18 6L6 18"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  check: '<path d="M5 12.5l4.5 4.5L19 7.5"/>',
  down: '<path d="M6 9l6 6 6-6"/>',
  more: '<circle cx="5" cy="12" r="1.3"/><circle cx="12" cy="12" r="1.3"/><circle cx="19" cy="12" r="1.3"/>',
  cpu: '<rect x="6" y="6" width="12" height="12" rx="2"/><path d="M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4"/>',
  lock: '<rect x="5" y="11" width="14" height="9" rx="2"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/>',
  pause: '<path d="M8 5v14M16 5v14"/>',
};
export function icon(n, cls = '') {
  return `<svg class="${cls}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">${P[n] || ''}</svg>`;
}
export const MIC = (c = '#0b0d1a') => `<svg viewBox="0 0 24 24" fill="none" stroke="${c}" stroke-width="2.4" stroke-linecap="round"><rect x="9" y="3" width="6" height="11" rx="3" fill="${c}"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3"/></svg>`;

const APP_BADGES = {
  'google-docs': ['#4b8df8', 'D'], 'google-sheets': ['#0f9d58', 'S'], 'google-slides': ['#f4b400', 'S'], gmail: ['#ea4335', 'M'],
  discord: ['#5865f2', 'Di'], slack: ['#4a154b', 'Sl'], chrome: ['#ffffff', 'G'], msedge: ['#0c8de2', 'E'], firefox: ['#ff7139', 'F'],
  notepad: ['#2b579a', 'N'], winword: ['#2b579a', 'W'], 'word-web': ['#2b579a', 'W'], code: ['#0078d4', '<>'], notion: ['#ffffff', 'N'],
  teams: ['#5059c9', 'T'], 'ms-teams': ['#5059c9', 'T'], outlook: ['#0f6cbd', 'O'], whatsapp: ['#25d366', 'W'], explorer: ['#f6c343', 'F'],
  windowsterminal: ['#2d2d2d', '>_'], vexcode: ['#d7262e', 'V'], chatgpt: ['#10a37f', 'AI'], youtube: ['#ff0000', '▶'],
};
export function appBadge(appKey, app, size = 30) {
  let [bg, l] = APP_BADGES[appKey] || [];
  if (!bg) {
    let h = 0; for (const c of app || '?') h = (h * 31 + c.charCodeAt(0)) % 360;
    bg = `hsl(${h} 55% 48%)`; l = (app || '?').slice(0, 1).toUpperCase();
  }
  const fg = bg === '#ffffff' ? '#0b0d1a' : '#fff';
  return `<div class="appi" style="background:${bg};color:${fg};${bg === '#ffffff' ? 'box-shadow:inset 0 0 0 1px var(--line-strong);' : ''}width:${size}px;height:${size}px;font-size:${size * 0.4}px">${esc(l)}</div>`;
}

export function avatar(name, color = '#ffcf6b', size = 22) {
  const l = (name || '?').trim().slice(0, 1).toUpperCase() || '?';
  return `<span class="av" style="width:${size}px;height:${size}px;font-size:${Math.round(size * 0.46)}px;background:linear-gradient(135deg, ${color}, color-mix(in srgb, ${color} 55%, #ff8a5c))">${esc(l)}</span>`;
}

export function timeStr(ts) {
  return new Date(ts).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
}
export function dayLabel(ts) {
  const d = new Date(ts); const now = new Date();
  const days = Math.round((new Date(now.toDateString()) - new Date(d.toDateString())) / 86400000);
  if (days === 0) return 'Today';
  if (days === 1) return 'Yesterday';
  if (days < 7) return d.toLocaleDateString([], { weekday: 'long' });
  return d.toLocaleDateString([], { month: 'long', day: 'numeric', year: d.getFullYear() === now.getFullYear() ? undefined : 'numeric' });
}
export function ago(ts) {
  const s = (Date.now() - ts) / 1000;
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  if (s < 172800) return `yesterday, ${timeStr(ts)}`;
  return new Date(ts).toLocaleDateString([], { month: 'short', day: 'numeric' }) + ', ' + timeStr(ts);
}

/** Render a word diff with deletions struck through and insertions highlighted. */
export function renderDiff(a, b) {
  return diffWords(a, b).map((o) => (o.op === 'eq' ? esc(o.w) : `<span class="${o.op}">${esc(o.w)}</span>`)).join(' ');
}

/** Voice fingerprint: radial bars seeded by an id. */
export function fingerprint(seed, c1, c2, size = 120) {
  let x = (seed * 9301 + 49297) % 233280;
  const rnd = () => (x = (x * 9301 + 49297) % 233280) / 233280;
  const n = 48; const r0 = size * 0.22; let out = '';
  for (let i = 0; i < n; i++) {
    const a = (2 * Math.PI * i) / n; const L = size * 0.12 + rnd() * size * 0.23;
    const x1 = size / 2 + r0 * Math.cos(a), y1 = size / 2 + r0 * Math.sin(a), x2 = size / 2 + (r0 + L) * Math.cos(a), y2 = size / 2 + (r0 + L) * Math.sin(a);
    out += `<line x1="${x1.toFixed(1)}" y1="${y1.toFixed(1)}" x2="${x2.toFixed(1)}" y2="${y2.toFixed(1)}" stroke="url(#fp${seed})" stroke-width="3" stroke-linecap="round" style="animation:pop 600ms var(--spring) both;animation-delay:${i * 9}ms;transform-origin:${size / 2}px ${size / 2}px"/>`;
  }
  return `<svg class="fp" width="${size}" height="${size}"><defs><linearGradient id="fp${seed}"><stop offset="0" stop-color="${c1}"/><stop offset="1" stop-color="${c2}"/></linearGradient></defs>${out}</svg>`;
}

// ---------------------------------------------------------------- toasts
export function toast(msg, ms = 2600) {
  let host = $('.toasts');
  if (!host) { host = document.createElement('div'); host.className = 'toasts'; document.body.appendChild(host); }
  const t = document.createElement('div');
  t.className = 'toast';
  t.innerHTML = `<span class="dot"></span>${esc(msg)}`;
  host.appendChild(t);
  setTimeout(() => { t.classList.add('out'); setTimeout(() => t.remove(), 220); }, ms);
}

// ---------------------------------------------------------------- menus
export function menu(anchor, items, onPick) {
  closeMenus();
  const m = document.createElement('div');
  m.className = 'menu';
  m.innerHTML = items.map((it, i) => (it === '-' ? '<hr>' : `<button data-i="${i}" class="${it.on ? 'on' : ''}">${esc(it.label)}</button>`)).join('');
  document.body.appendChild(m);
  const r = anchor.getBoundingClientRect();
  const mw = m.offsetWidth, mh = m.offsetHeight;
  m.style.left = Math.min(window.innerWidth - mw - 8, r.left) + 'px';
  m.style.top = (r.bottom + mh + 8 > window.innerHeight ? r.top - mh - 6 : r.bottom + 6) + 'px';
  m.addEventListener('click', (e) => { const b = e.target.closest('button'); if (!b) return; const it = items[+b.dataset.i]; closeMenus(); onPick(it); });
  setTimeout(() => document.addEventListener('pointerdown', outside, { once: true }), 0);
  function outside(e) { if (!m.contains(e.target)) closeMenus(); else document.addEventListener('pointerdown', outside, { once: true }); }
}
export function closeMenus() { $$('.menu').forEach((m) => m.remove()); }

// ---------------------------------------------------------------- sheets
export function sheet(html, { onMount, wide } = {}) {
  const s = document.createElement('div');
  s.className = 'scrim';
  s.innerHTML = `<div class="sheet" style="${wide ? 'width:min(720px, calc(100vw - 80px))' : ''}">${html}</div>`;
  document.body.appendChild(s);
  const close = () => { s.querySelector('.sheet').classList.add('closing'); s.style.animation = 'fade-in 180ms ease reverse both'; setTimeout(() => s.remove(), 180); };
  s.addEventListener('pointerdown', (e) => { if (e.target === s) close(); });
  s.querySelectorAll('[data-close]').forEach((b) => b.addEventListener('click', close));
  onMount && onMount(s.querySelector('.sheet'), close);
  return close;
}

export function confirmSheet(title, body, okLabel = 'OK', danger = false) {
  return new Promise((resolve) => {
    sheet(`<div class="h3" style="font-size:18px">${esc(title)}</div><div class="sub">${esc(body)}</div>
      <div class="row" style="justify-content:flex-end;margin-top:22px"><button class="btn ghost" data-close>Cancel</button><button class="btn ${danger ? 'danger' : ''}" data-ok>${esc(okLabel)}</button></div>`, {
      onMount: (el, close) => {
        el.querySelector('[data-ok]').addEventListener('click', () => { close(); resolve(true); });
        el.querySelector('[data-close]').addEventListener('click', () => resolve(false));
      },
    });
  });
}

// ---------------------------------------------------------------- controls
/** Segmented control HTML. */
export function seg(name, options, value) {
  return `<div class="seg" data-seg="${esc(name)}"><span class="thumb"></span>${options.map(([v, l]) => `<button data-v="${esc(v)}" class="${v === value ? 'on' : ''}">${esc(l)}</button>`).join('')}</div>`;
}
/** Position segmented thumbs (call after mount and on change). */
export function layoutSegs(root) {
  $$('.seg', root).forEach((s) => {
    const on = $('button.on', s); const th = $('.thumb', s);
    if (!on || !th) { th && (th.style.width = '0'); return; }
    th.style.left = on.offsetLeft + 'px'; th.style.width = on.offsetWidth + 'px';
  });
}
/** Wire segmented controls: onChange(name, value). */
export function wireSegs(root, onChange) {
  layoutSegs(root);
  root.addEventListener('click', (e) => {
    const b = e.target.closest('.seg button'); if (!b) return;
    const s = b.parentElement; $$('button', s).forEach((x) => x.classList.toggle('on', x === b));
    layoutSegs(s.parentElement || root);
    onChange(s.dataset.seg, b.dataset.v);
  });
}
export const tog = (name, on, extra = '') => `<span class="tog ${on ? 'on' : ''} ${extra}" data-tog="${esc(name)}" role="switch" aria-checked="${!!on}"></span>`;
