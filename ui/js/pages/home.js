import { esc, appBadge, timeStr, icon, sheet, $ } from '../ui.js';
import { countAll } from '../motion.js';
import { fmtMinutes, fmtMs } from '../logic.js';

let ctxRef = null, elRef = null;

function greeting(name) {
  const h = new Date().getHours();
  const part = h < 5 ? 'Up late' : h < 12 ? 'Good morning' : h < 17 ? 'Good afternoon' : 'Good evening';
  return name ? `${part}, ${name}` : part;
}

function recentRow(d, i) {
  const search = d.kind === 'search' || d.kind === 'address_bar';
  const label = search ? (d.kind === 'address_bar' ? 'Search' : 'Search box') : null;
  return `<div class="recent-row" data-id="${d.id}" style="--i:${i}">${appBadge(d.app_key, d.app)}
    <div class="grow"><div class="txt ellipsis">${esc(d.final_text.replace(/\n/g, ' ⏎ '))}</div><div class="k n" style="margin-top:3px">${esc(d.app)}${label ? ' · ' + label : ''} · ${timeStr(d.ts)}</div></div>
    <span class="pillb ${search ? 'gold' : ''}">${search ? 'no punctuation' : `${d.words} word${d.words === 1 ? '' : 's'}`}</span></div>`;
}

export async function render(el, ctx) {
  ctxRef = ctx; elRef = el;
  const h = await ctx.call('home_data');
  const s = h.stats;
  const now = new Date();
  const date = now.toLocaleDateString([], { weekday: 'long', month: 'long', day: 'numeric' });
  const vsAvg = s.avg_words_per_day > 0 ? Math.round((s.today_words / s.avg_words_per_day - 1) * 100) : null;
  const tiles = [
    ['Words today', `<span data-count="${s.today_words}">0</span>`, vsAvg == null ? 'your first day' : `${vsAvg >= 0 ? '+' : ''}${vsAvg}% vs avg`, vsAvg != null && vsAvg >= 0],
    ['Time saved', `<span data-count="${Math.round(s.today_time_saved_min)}" data-suf=" min">0</span>`, `vs typing at ${Math.round(s.typing_wpm)} WPM`, false],
    ['Speaking speed', `<span data-count="${Math.round(s.wpm_7d)}" data-suf=" WPM">0</span>`, 'your 7-day average', false],
    ['Streak', `<span class="grad" data-count="${s.streak}" data-suf=" day${s.streak === 1 ? '' : 's'}">0</span>`, `best: ${s.best_streak}`, false],
  ];
  const mx = Math.max(1, ...s.week);
  const todayIdx = (now.getDay() + 6) % 7;
  const week = s.week.map((v, i) => `<div><div class="bar-wrap"><div class="bar ${i === todayIdx ? 'today' : v ? '' : 'zero'}" style="--i:${i};height:${Math.max(4, (v / mx) * 130).toFixed(0)}px" title="${v.toLocaleString()} words"></div></div><span class="k">${'MTWTFSS'[i]}</span></div>`).join('');
  const L = h.latency || {};
  const lay = h.layers.layers;
  const steps = [
    ['Parakeet', 'speech → text', L.stt, h.layers.stt ? 'ok' : 'warn'],
    ['Cleanup', 'fillers, wording', L.clean, !lay.cleanup ? 'off' : h.layers.llm ? 'ok' : 'warn'],
    ['Check', 'punctuation', L.check, lay.grammar ? 'ok' : 'off'],
    ['Insert', lay.smart_insert ? 'smart insert' : 'typed', L.insert, 'ok'],
  ];
  const pipe = steps.map(([a, b, ms, st], i) => `<div class="step" data-go="Models"><span class="ic ${st === 'ok' ? '' : st}" style="--i:${i}">${st === 'ok' ? '✓' : st === 'off' ? '–' : '!'}</span><div><div style="font-size:13px;font-weight:700">${a}</div><div class="k n">${b}${ms != null && st === 'ok' ? ' · ' + fmtMs(ms) : st === 'warn' ? ' · model needed' : st === 'off' ? ' · off' : ''}</div></div></div>` + (i < 3 ? `<div class="line ${steps[i + 1][3] === 'off' ? 'off' : ''}" style="--i:${i}"></div>` : '')).join('');

  el.innerHTML = `
  <div class="head"><div><div class="h2">${esc(greeting(h.user_name))}</div><div class="sub">${esc(date)} · ${s.today_dictations} dictation${s.today_dictations === 1 ? '' : 's'} today</div></div>
    <div class="row"><button class="btn ghost" id="pause">${h.paused ? 'Resume Halo' : 'Pause Halo'}</button><button class="btn" id="try">Try a dictation</button></div></div>
  <div class="tiles stagger">${tiles.map(([k, v, sub, up], i) => `<div class="card" style="--i:${i}"><div class="k">${k}</div><div class="big">${v}</div><div class="${up ? 'up' : 'down'}" style="margin-top:4px">${esc(sub)}</div></div>`).join('')}</div>
  <div class="home-grid">
    <div class="card" style="padding-bottom:8px"><div class="row" style="justify-content:space-between"><span class="h3">Recent</span><span class="link" data-go="History">See all in History →</span></div>
      <div class="stagger mt8" id="recent">${h.recent.length ? h.recent.map(recentRow).join('') : `<div class="empty"><div class="h3">Nothing yet</div>Hold ${esc(h.hotkey)} in any app and start talking.</div>`}</div></div>
    <div style="display:flex;flex-direction:column;gap:16px">
      <div class="card"><div class="row" style="justify-content:space-between"><span class="h3">This week</span><span class="k"><span data-count="${s.week_total}">0</span> words</span></div><div class="weekbars">${week}</div></div>
      <div class="card row" style="gap:18px"><span class="key" id="homekey">${esc(h.hotkey)}</span><div><div class="h3">${h.mode === 'toggle' ? 'Tap to talk anywhere' : 'Hold to talk anywhere'}</div><div class="k n" style="margin-top:4px">${h.mode === 'toggle' ? 'Tap again to stop.' : 'Let go and Halo types it in. A quick tap goes hands-free.'} Change it in Settings.</div></div></div>
    </div>
  </div>
  <div class="card pipe">${pipe}</div>`;
  countAll(el);
  el.onclick = (e) => {
    const g = e.target.closest('[data-go]'); if (g) ctx.go(g.dataset.go);
    const r = e.target.closest('.recent-row'); if (r) ctx.go('History', { open: +r.dataset.id });
  };
  $('#pause', el).addEventListener('click', async () => {
    const paused = await ctx.call('pause_toggle');
    $('#pause', el).textContent = paused ? 'Resume Halo' : 'Pause Halo';
    ctx.settings.paused = paused;
    ctx.toast(paused ? 'Halo is paused. The hotkey does nothing until you resume.' : 'Halo is listening for your hotkey again.');
  });
  $('#try', el).addEventListener('click', () => trySheet(ctx, h.hotkey, h.mode));
}

function trySheet(ctx, hotkey, mode) {
  sheet(`<div class="lbl">Try a dictation</div><div class="h3" style="font-size:20px;margin-top:8px">${mode === 'toggle' ? 'Tap' : 'Hold'} <span class="key sm">${esc(hotkey)}</span> and say something</div>
    <div class="sub">Try: “So um, the intake works now but the claw stalls sometimes. New line. Scratch that.”</div>
    <textarea class="input try-box mt16" id="trybox" placeholder="Your words land here…"></textarea>
    <div class="row mt12" style="justify-content:space-between"><span class="k n" id="trystate">Click in the box first so Halo knows where to type.</span><button class="btn ghost" data-close>Done</button></div>`, {
    onMount: (el) => { setTimeout(() => el.querySelector('#trybox').focus(), 60); },
  });
}

export function onEvent(name, p) {
  if (!elRef) return;
  if (name === 'dictation') { if (elRef.isConnected) render(elRef, ctxRef); }
  if (name === 'state') {
    const st = document.querySelector('#trystate');
    if (st) st.textContent = p.phase === 'listening' ? 'Listening…' : p.phase === 'polishing' ? 'Polishing…' : p.phase === 'inserted' ? `Inserted ${p.words} words in ${fmtMs(p.ms)}.` : p.phase === 'error' ? `${p.reason}. ${p.detail || ''}` : st.textContent;
    const k = document.querySelector('#homekey');
    if (k) k.classList.toggle('pressed', p.phase === 'listening');
  }
  if (name === 'hotkey') render(elRef, ctxRef);
}
export function destroy() { elRef = null; }
