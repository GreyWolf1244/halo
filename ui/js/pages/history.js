import { esc, appBadge, avatar, timeStr, dayLabel, icon, renderDiff, menu, confirmSheet, $, $$ } from '../ui.js';
import { diffWords, diffSummary, fmtMs } from '../logic.js';

const S = { q: '', app: '', kind: '', range: '', items: [], open: null, view: 'cleaned', editing: false, done: false };
let ctxRef, elRef, searchTimer;
const PAGE = 40;

function since() {
  const d = new Date(); d.setHours(0, 0, 0, 0);
  if (S.range === 'today') return d.getTime();
  if (S.range === 'week') return d.getTime() - 6 * 86400000;
  return undefined;
}

async function load(reset = true) {
  const query = { q: S.q || null, app: S.app || null, kind: S.kind || null, since: since() ?? null, limit: PAGE, offset: reset ? 0 : S.items.length };
  const rows = await ctxRef.call('history_list', { query });
  S.items = reset ? rows : S.items.concat(rows);
  S.done = rows.length < PAGE;
}

function wpm(d) { return d.duration_ms > 1500 ? Math.round(d.words / (d.duration_ms / 60000)) : null; }

function card(d, i) {
  const open = S.open === d.id;
  const search = d.kind === 'search' || d.kind === 'address_bar';
  const meta = [`${d.words} word${d.words === 1 ? '' : 's'}`, `${Math.max(1, Math.round(d.duration_ms / 1000))}s`, wpm(d) ? `${wpm(d)} WPM` : null, search ? 'search box' : null, d.latency?.total ? `ready in ${fmtMs(d.latency.total)}` : null].filter(Boolean).join(' · ');
  const appName = d.host ? `${d.app}` : d.app;
  const text = d.edited_text ?? d.final_text;
  let body = `<div class="body-text selectable">${esc(text).replace(/\n/g, '<br>')}</div>`;
  if (open) {
    const ops = diffWords(d.raw, d.final_text);
    const sum = diffSummary(ops);
    const views = [['cleaned', 'Cleaned'], ['diff', 'Show changes'], ['raw', 'Raw']];
    const shown = S.editing
      ? `<textarea class="input mt12" id="edit" style="min-height:110px">${esc(text)}</textarea><div class="k n mt8">Fix anything Halo got wrong. Halo learns the word fixes for ${esc(d.speaker || 'this voice')}.</div>`
      : S.view === 'diff' ? `<div class="diff selectable">${renderDiff(d.raw, d.final_text)}</div>`
      : S.view === 'raw' ? `<div class="diff selectable">${esc(d.raw)}</div>`
      : `<div class="diff selectable">${esc(text)}</div>`;
    body = `<div class="more appear">
      <div class="row mt12" style="gap:8px">${views.map(([v, l]) => `<button class="pillb ${S.view === v && !S.editing ? (v === 'diff' ? 'gradbg' : 'on') : ''}" data-view="${v}">${l}</button>`).join('')}
        <span class="grow"></span>${d.style ? `<span class="pillb">${esc(d.style)}</span>` : ''}${d.commands?.length ? `<span class="pillb">${esc(d.commands.join(', '))}</span>` : ''}</div>
      ${shown}
      <div class="row mt12 k" style="gap:10px"><span class="pillb teal">${sum.fixes} fix${sum.fixes === 1 ? '' : 'es'}</span><span class="pillb" style="color:var(--del-fg);background:var(--del-bg)">${sum.fillers} filler${sum.fillers === 1 ? '' : 's'} removed</span>
        ${d.latency ? `<span class="k n">Parakeet ${fmtMs(d.latency.stt)} · cleanup ${fmtMs(d.latency.clean)} · check ${fmtMs(d.latency.check)} · insert ${fmtMs(d.latency.insert)}</span>` : ''}</div>
      <div class="hactions">${S.editing
        ? `<button class="btn" data-act="save">${icon('check')}Save &amp; teach</button><button class="btn ghost" data-act="cancel">Cancel</button>`
        : `<button class="btn ghost" data-act="copy">${icon('copy')}Copy</button><button class="btn ghost" data-act="reinsert">${icon('insert')}Insert again</button>
           <button class="btn ghost" data-act="reclean">${icon('sparkle')}Re-clean: ${esc(cap(d.style || 'casual'))} ${icon('down')}</button>
           <button class="btn ghost" data-act="edit">${icon('edit')}Edit</button>
           ${d.audio ? `<button class="btn ghost" data-act="play">${icon('play')}Play audio</button>` : ''}
           <span class="grow"></span><button class="btn ghost" data-act="delete" title="Delete">${icon('trash')}</button>`}</div>
    </div>`;
  }
  return `<div class="card hcard ${open ? 'sel' : ''}" data-id="${d.id}" style="--i:${i}">
    <div class="row" style="gap:12px">${appBadge(d.app_key, d.app)}
      <div class="grow"><div style="font-size:13.5px;font-weight:700">${esc(appName)}${d.host ? ` <span class="k n">· ${esc(d.host)}</span>` : ''}</div><div class="k n" style="margin-top:2px">${esc(meta)}</div></div>
      ${d.speaker ? `<span class="chip">${avatar(d.speaker, '#ffcf6b', 18)}${esc(d.speaker)}</span>` : '<span class="chip" style="padding-left:10px">Unknown voice</span>'}
      ${d.edited_text != null ? '<span class="pillb teal">edited</span>' : ''}
      <span class="k">${timeStr(d.ts)}</span></div>${body}</div>`;
}
const cap = (s) => s.charAt(0).toUpperCase() + s.slice(1);

function list() {
  if (!S.items.length) return `<div class="empty card mt24"><div class="h3">${S.q || S.app || S.kind || S.range ? 'No matches' : 'No dictations yet'}</div>${S.q ? 'Try different words.' : 'Everything you dictate shows up here.'}</div>`;
  let html = '', last = '';
  const groups = new Map();
  S.items.forEach((d) => { const l = dayLabel(d.ts); groups.set(l, (groups.get(l) || 0) + 1); });
  S.items.forEach((d, i) => {
    const l = dayLabel(d.ts);
    if (l !== last) { html += `<div class="daylabel">${esc(l)}${l === 'Today' || l === 'Yesterday' ? ` · ${groups.get(l)}${S.done ? '' : '+'} dictation${groups.get(l) === 1 ? '' : 's'}` : ''}</div>`; last = l; }
    html += card(d, i % PAGE);
  });
  if (!S.done) html += '<div class="row mt16" style="justify-content:center"><button class="btn ghost" id="more">Load more</button></div>';
  return html;
}

async function renderList() {
  const host = $('#hlist', elRef);
  host.innerHTML = list();
  host.classList.remove('stagger'); void host.offsetWidth; host.classList.add('stagger');
}

function rerenderCard(id) {
  const d = S.items.find((x) => x.id === id);
  const old = $(`.hcard[data-id="${id}"]`, elRef);
  if (!d || !old) return renderList();
  const tmp = document.createElement('div');
  tmp.innerHTML = card(d, 0);
  const n = tmp.firstElementChild; n.style.animation = 'none';
  old.replaceWith(n);
}

export async function render(el, ctx, opts = {}) {
  ctxRef = ctx; elRef = el;
  if (opts.open) { S.open = opts.open; S.view = 'diff'; }
  const apps = await ctx.call('history_apps');
  await load(true);
  if (opts.open && !S.items.some((d) => d.id === opts.open)) { const d = await ctx.call('history_get', { id: opts.open }); if (d) S.items.unshift(d); }
  const chip = (k, v, l) => `<button class="pillb ${S[k] === v ? 'on' : ''}" data-f="${k}" data-v="${esc(v)}">${esc(l)}</button>`;
  el.innerHTML = `
    <div class="head center"><div class="h2">History</div><label class="search" style="width:380px">${icon('search')}<input id="q" placeholder="Search everything you've said…" value="${esc(S.q)}"></label></div>
    <div class="filters" id="filters">${chip('app', '', 'All apps')}${apps.slice(0, 6).map(([a]) => chip('app', a, a)).join('')}<span style="width:10px"></span>${chip('kind', 'search', 'Search boxes')}${chip('range', 'today', 'Today')}${chip('range', 'week', 'This week')}</div>
    <div id="hlist" class="stagger"></div>`;
  renderList();
  if (opts.open) setTimeout(() => $(`.hcard[data-id="${opts.open}"]`, el)?.scrollIntoView({ block: 'center', behavior: 'smooth' }), 200);

  $('#q', el).addEventListener('input', (e) => { clearTimeout(searchTimer); searchTimer = setTimeout(async () => { S.q = e.target.value.trim(); await load(true); renderList(); }, 180); });
  $('#filters', el).addEventListener('click', async (e) => {
    const b = e.target.closest('[data-f]'); if (!b) return;
    const k = b.dataset.f, v = b.dataset.v;
    S[k] = S[k] === v && k !== 'app' ? '' : v;
    $$('[data-f]', el).forEach((x) => x.classList.toggle('on', S[x.dataset.f] === x.dataset.v));
    await load(true); renderList();
  });
  el.addEventListener('click', async (e) => {
    if (e.target.closest('#more')) { await load(false); renderList(); return; }
    const c = e.target.closest('.hcard'); if (!c) return;
    const id = +c.dataset.id;
    const d = S.items.find((x) => x.id === id);
    const v = e.target.closest('[data-view]');
    if (v) { S.view = v.dataset.view; S.editing = false; rerenderCard(id); return; }
    const a = e.target.closest('[data-act]');
    if (a) return act(a, d);
    if (S.open !== id && !e.target.closest('textarea')) {
      const prev = S.open; S.open = id; S.view = 'cleaned'; S.editing = false;
      if (prev) rerenderCard(prev);
      rerenderCard(id);
    }
  });
}

async function act(btn, d) {
  const ctx = ctxRef;
  const a = btn.dataset.act;
  if (a === 'copy') { await ctx.call('copy_text', { content: d.edited_text ?? d.final_text }); ctx.toast('Copied'); }
  if (a === 'reinsert') { await ctx.call('history_reinsert', { id: d.id }); ctx.toast('Inserting into the app you were in…'); }
  if (a === 'edit') { S.editing = true; rerenderCard(d.id); setTimeout(() => $('#edit', elRef)?.focus(), 30); }
  if (a === 'cancel') { S.editing = false; rerenderCard(d.id); }
  if (a === 'save') {
    const text = $('#edit', elRef).value;
    const nd = await ctx.call('history_edit', { id: d.id, content: text });
    Object.assign(d, nd); S.editing = false; rerenderCard(d.id);
    ctx.toast(d.speaker ? `Saved. Halo learned the fixes for ${d.speaker}.` : 'Saved.');
  }
  if (a === 'reclean') {
    menu(btn, [{ label: 'Casual', v: 'casual', on: d.style === 'casual' }, { label: 'Formal', v: 'formal', on: d.style === 'formal' }, { label: 'Verbatim (no cleanup)', v: 'verbatim', on: d.style === 'verbatim' }], async (it) => {
      btn.innerHTML = '<span class="prog indet" style="width:60px;height:6px"><i></i></span>';
      try { const nd = await ctx.call('history_reclean', { id: d.id, style: it.v }); Object.assign(d, nd); S.view = 'diff'; } catch (e) { ctx.toast(String(e)); }
      rerenderCard(d.id);
    });
  }
  if (a === 'play') {
    try { const url = await ctx.call('history_audio', { id: d.id }); new Audio(url).play(); } catch (e) { ctx.toast(String(e)); }
  }
  if (a === 'delete') {
    if (!(await confirmSheet('Delete this dictation?', 'It will be removed from History and Stats.', 'Delete', true))) return;
    await ctx.call('history_delete', { id: d.id });
    S.items = S.items.filter((x) => x.id !== d.id); S.open = null; renderList();
  }
}

export async function onEvent(name) {
  if (name === 'dictation' && elRef?.isConnected) { await load(true); renderList(); }
}
export function destroy() { elRef = null; }
