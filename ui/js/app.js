// Main window: title bar, sidebar with a springy active indicator, page
// router with directional slide transitions, appearance (theme, accent,
// reduce motion), and backend events.
import { call, on, isTauri } from './api.js';
import { installSpringEasings, setReducedMotion, spring } from './motion.js';
import { icon, esc, toast, $, $$ } from './ui.js';
import { attachDictKey } from './dictkey.js';
import { isRecording } from './keyrec.js';
import { renderNotice } from './uplink.js';

const PAGES = ['Home', 'History', 'Stats', 'Speakers', 'Dictionary', 'Models', 'Settings'];
const loaders = {
  Home: () => import('./pages/home.js'),
  History: () => import('./pages/history.js'),
  Stats: () => import('./pages/stats.js'),
  Speakers: () => import('./pages/speakers.js'),
  Dictionary: () => import('./pages/dictionary.js'),
  Models: () => import('./pages/models.js'),
  Settings: () => import('./pages/settings.js'),
};

const ctx = {
  call, on, toast, isTauri,
  settings: null,
  info: null,
  page: null,
  current: null,
  go,
  async setSettings(patch) {
    ctx.settings = await call('settings_set', { patch });
    applyAppearance(ctx.settings);
    renderSideFooter();
    return ctx.settings;
  },
};
window.__halo = ctx;

// ---------------------------------------------------------------- appearance
const mq = window.matchMedia('(prefers-color-scheme: light)');
function applyAppearance(s) {
  const theme = s.theme === 'system' ? (mq.matches ? 'light' : 'dark') : s.theme;
  document.documentElement.dataset.theme = theme;
  document.documentElement.dataset.accent = s.accent || 'aurora';
  setReducedMotion(!!s.reduce_motion);
}
mq.addEventListener?.('change', () => ctx.settings && applyAppearance(ctx.settings));

// ---------------------------------------------------------------- sidebar
let navSpring = null;
function renderSide() {
  const side = $('#side');
  side.innerHTML = `<span class="nav-bar"></span>${PAGES.map((p) => `<div class="nav" data-page="${p}">${icon(p)}${p}</div>`).join('')}
    <div class="spacer"></div><div class="card hold-card" id="holdcard"></div>`;
  side.addEventListener('click', (e) => {
    const n = e.target.closest('.nav');
    if (n) go(n.dataset.page);
    if (e.target.closest('#holdcard')) go('Settings');
  });
  const bar = $('.nav-bar', side);
  navSpring = spring(0, { stiffness: 320, damping: 28, onUpdate: (v) => (bar.style.transform = `translateY(${v}px)`) });
  renderSideFooter();
}
function moveNavBar(page) {
  const n = $(`.nav[data-page="${page}"]`);
  if (!n) return;
  $$('.nav').forEach((x) => x.classList.toggle('on', x === n));
  const y = n.offsetTop + (n.offsetHeight - 20) / 2;
  if (navSpring.value === 0 && !navSpring.moved) { navSpring.jump(y); navSpring.moved = true; } else navSpring.set(y);
}
async function renderSideFooter() {
  const el = $('#holdcard');
  if (!el || !ctx.settings) return;
  let status = { cls: '', text: 'All layers ready · CPU' };
  try {
    const m = await call('models_status');
    const ready = (id) => m.models.find((x) => x.id === id)?.ready;
    const llm = { '0.5b': 'llm-0.5b', '1.5b': 'llm-1.5b', '3b': 'llm-3b' }[m.llm_size];
    if (!ready('stt')) status = { cls: 'bad', text: 'Speech model needed' };
    else if (m.layers.cleanup && !ready(llm)) status = { cls: 'warn', text: 'Cleanup model missing' };
    else status = { cls: '', text: `All layers ready · ${m.compute}` };
  } catch {}
  if (ctx.settings.paused) status = { cls: 'off', text: 'Paused' };
  if (ctx.info?.hook_error) status = { cls: 'bad', text: 'Hotkey unavailable' };
  el.innerHTML = `<div class="k">${ctx.settings.mode === 'toggle' ? 'Tap to talk' : 'Hold to talk'}</div>
    <div class="row mt8"><span class="key sm">${esc(ctx.settings.hotkey_label || 'Right Alt')}</span></div>
    <div class="state"><span class="dot ${status.cls}"></span>${esc(status.text)}</div>`;
}

// ---------------------------------------------------------------- router
let navToken = 0;
async function go(page, opts = {}) {
  if (!PAGES.includes(page)) page = 'Home';
  const main = $('#main');
  const prevIdx = PAGES.indexOf(ctx.page);
  const idx = PAGES.indexOf(page);
  if (ctx.page === page && !opts.force) return;
  const token = ++navToken;
  moveNavBar(page);
  const forward = prevIdx < 0 || idx >= prevIdx;
  const old = $('.page', main);
  if (old) {
    old.classList.add(forward ? 'leave-l' : 'leave-r');
    setTimeout(() => old.remove(), 200);
  }
  try { ctx.current?.destroy?.(); } catch {}
  ctx.page = page;
  const mod = await loaders[page]();
  if (token !== navToken) return;
  const el = document.createElement('div');
  el.className = `page ${prevIdx < 0 ? 'appear' : forward ? 'enter-r' : 'enter-l'}`;
  el.dataset.page = page;
  main.appendChild(el);
  ctx.current = mod;
  try {
    await mod.render(el, ctx, opts);
  } catch (e) {
    console.error(e);
    el.innerHTML = `<div class="empty"><div class="h3">Something went wrong</div>${esc(e?.message || e)}</div>`;
  }
  if (!opts.noHash) history.replaceState(null, '', '#' + page.toLowerCase());
}

// ---------------------------------------------------------------- title bar
function wireTitlebar() {
  $$('[data-win]').forEach((b) => b.addEventListener('click', async () => {
    const a = b.dataset.win;
    if (a === 'min') call('window_minimize');
    if (a === 'max') { await call('window_toggle_maximize'); document.documentElement.classList.toggle('maximized'); }
    if (a === 'close') call('window_close');
  }));
  $('.tbar').addEventListener('dblclick', (e) => { if (!e.target.closest('.ctl')) { call('window_toggle_maximize'); document.documentElement.classList.toggle('maximized'); } });
}
function setStatus(html) {
  const s = $('#tstatus');
  s.innerHTML = html;
  if (html) s.firstElementChild?.classList.add('appear');
}

// ---------------------------------------------------------------- boot
async function boot() {
  installSpringEasings();
  document.documentElement.classList.add(isTauri ? 'native' : 'solid');
  [ctx.settings, ctx.info] = await Promise.all([call('settings_get'), call('app_info')]);
  // Linux has no Mica: use the plain, solid look.
  if (ctx.info?.platform === 'linux') document.documentElement.classList.add('linux', 'solid');
  applyAppearance(ctx.settings);
  // Windows: the dictation key works with Halo's own window in front too (dictkey.js).
  if (ctx.info?.page_keys) {
    let listening = false;
    on('halo://state', (s) => { listening = s.phase === 'listening'; });
    on('halo://hotkey', (h) => { if (h.vk) { ctx.settings.hotkey_vk = h.vk; ctx.settings.hotkey_mods = h.mods; } });
    attachDictKey(window, document, {
      send: (action) => {
        if (ctx.info?.debug_keys) call('debug_log', { msg: `dictation key ${action}` }).catch(() => {});
        call('dictation_key', { action }).catch(() => {});
      },
      getKey: () => ({ vk: ctx.settings.hotkey_vk, mods: ctx.settings.hotkey_mods, paused: ctx.settings.paused }),
      isRecording,
      isListening: () => listening,
    });
  }
  wireTitlebar();
  renderSide();
  const hash = (location.hash || '').slice(1);
  const start = PAGES.find((p) => p.toLowerCase() === hash) || 'Home';
  if (!ctx.settings.onboarded && !/no-onboarding/.test(location.search)) {
    const onb = await import('./pages/onboarding.js');
    onb.start(ctx, () => go(start, { force: true }));
  }
  go(start);

  on('halo://navigate', (p) => {
    if (p.startsWith('onboarding:')) { ctx.onboardingStep?.(p.slice(11)); return; }
    go(p.charAt(0).toUpperCase() + p.slice(1));
  });
  on('halo://settings', (s) => { ctx.settings = { ...ctx.settings, ...s }; applyAppearance(ctx.settings); renderSideFooter(); ctx.current?.onEvent?.('settings', s); });
  on('halo://models-changed', () => { renderSideFooter(); ctx.current?.onEvent?.('models-changed'); });
  on('halo://model-progress', (p) => ctx.current?.onEvent?.('model-progress', p));
  on('halo://dictation', (d) => ctx.current?.onEvent?.('dictation', d));
  on('halo://hotkey', async (h) => { ctx.settings.hotkey_label = h.label; try { ctx.info = await call('app_info'); } catch {} renderSideFooter(); ctx.current?.onEvent?.('hotkey', h); });
  on('halo://level', (v) => ctx.current?.onEvent?.('level', v));
  on('halo://state', (s) => {
    if (s.phase === 'listening') setStatus(`<span class="pillb teal"><span class="dot"></span>Listening${s.latched ? ' · hands-free' : ''}</span>`);
    else if (s.phase === 'polishing') setStatus('<span class="pillb">Polishing…</span>');
    else setStatus('');
    ctx.current?.onEvent?.('state', s);
  });
  // Uplink: the small "Incoming transmission" notice, and the Settings card.
  on('halo://uplink', (u) => { renderNotice(u, call); ctx.current?.onEvent?.('uplink', u); });
  call('uplink_status').then((u) => renderNotice(u, call)).catch(() => {});
  window.addEventListener('resize', () => moveNavBar(ctx.page));
}
boot();
