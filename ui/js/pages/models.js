import { esc, tog, icon, confirmSheet, $ } from '../ui.js';
import { countAll } from '../motion.js';
import { fmtBytes, fmtMs } from '../logic.js';

let ctxRef, elRef, status, progress = {};
const LLM_IDS = { '0.5b': 'llm-0.5b', '1.5b': 'llm-1.5b', '3b': 'llm-3b' };

function dlBlock(m) {
  if (!m) return '';
  const p = progress[m.id];
  if (m.ready) return '';
  if (p && (p.phase === 'download' || p.phase === 'verify' || p.phase === 'extract')) {
    // Every phase reports real progress (v0.2.1): bytes received, bytes checked, archive bytes unpacked.
    const pct = p.total ? Math.min(100, (p.done / p.total) * 100) : 0;
    const label = p.phase === 'download' ? `${fmtBytes(p.done)} of ${fmtBytes(p.total)}${p.rate ? ` · ${fmtBytes(p.rate)}/s` : ''}` : `${p.phase === 'verify' ? 'Verifying…' : 'Unpacking…'} ${Math.floor(pct)}%`;
    return `<div class="dl"><div class="prog"><i style="width:${pct.toFixed(1)}%"></i></div><div class="row k n mt8" style="justify-content:space-between"><span>${label}</span><button class="link" data-cancel>Pause</button></div></div>`;
  }
  if (m.downloading || m.queued) return `<div class="dl"><div class="prog indet"><i></i></div><div class="k n mt8">${m.queued ? 'Queued…' : 'Starting…'}</div></div>`;
  const failed = p?.phase === 'error';
  const resume = failed ? `Retry${m.partial > 0 ? ` (${fmtBytes(m.partial)} of ${fmtBytes(m.size)} kept)` : ''}` : m.partial > 0 ? `Resume (${fmtBytes(m.partial)} of ${fmtBytes(m.size)})` : `Download · ${fmtBytes(m.size)}`;
  return `<div class="dl row">${failed ? `<span class="k" style="color:var(--bad)">${esc(p.message || 'Download failed')}</span>` : ''}<button class="btn sm" data-dl="${m.id}">${resume}</button></div>`;
}

export async function render(el, ctx) {
  ctxRef = ctx; elRef = el;
  status = await ctx.call('models_status');
  // Progress seen while this page was closed can be stale: a model that is no
  // longer downloading shows its Resume/Retry button, not a frozen bar.
  for (const m of status.models) {
    const p = progress[m.id];
    if (p && ['download', 'verify', 'extract'].includes(p.phase) && (m.ready || (!m.downloading && !m.queued))) delete progress[m.id];
  }
  const M = (id) => status.models.find((m) => m.id === id);
  const L = status.latency || {};
  const lay = status.layers;
  const llm = M(LLM_IDS[status.llm_size]);
  // Speed / Balanced / Quality (v0.1.9). Auto follows the hardware check.
  const SPEED_HINT = { speed: 'rule-based cleanup only, text goes in right away', balanced: 'the model cleans up only when it fits in about a second', quality: 'the model cleans up whenever the text needs it' };
  const speedRow = () => `<div class="row" style="gap:6px;flex-wrap:wrap">${[['auto', 'Auto'], ['speed', 'Speed'], ['balanced', 'Balanced'], ['quality', 'Quality']].map(([v, l]) => `<button class="pillb ${(status.speed || 'auto') === v ? 'on' : ''}" data-speed="${v}">${l}</button>`).join('')}</div><div class="k n mt8">${(status.speed || 'auto') === 'auto' ? `Auto picked ${esc((status.speed_effective || 'balanced').replace(/^./, (c) => c.toUpperCase()))} for this computer · ` : ''}${esc(SPEED_HINT[status.speed_effective] || '')}</div>`;
  const layers = [
    { n: 1, role: 'Speech → text', name: 'Parakeet TDT 0.6B v2', meta: `NVIDIA · English · int8 · ${fmtBytes(M('stt').size)} download`, ms: L.stt, col: '#5ff5dc', key: null, on: true, model: M('stt'), opts: '' },
    { n: 2, role: 'Who is talking', name: 'Speaker ID (3D-Speaker ERes2Net)', meta: `runs alongside layer 1 · ${fmtBytes(M('speaker').size)}`, ms: L.speaker, col: '#ffcf6b', key: 'speaker', on: lay.speaker, model: M('speaker'), opts: '' },
    { n: 3, role: 'Clean up', name: llm.name, meta: `removes fillers, fixes wording · ${fmtBytes(llm.size)} · llama.cpp`, ms: L.clean, col: '#9b7bff', key: 'cleanup', on: lay.cleanup, model: llm,
      opts: `${speedRow()}<div class="row mt8" style="gap:6px">${[['0.5b', 'Light'], ['1.5b', 'Standard'], ['3b', 'Thorough']].map(([v, l]) => `<button class="pillb ${status.llm_size === v ? 'on' : ''}" data-size="${v}" title="${esc(M(LLM_IDS[v]).name)} · ${fmtBytes(M(LLM_IDS[v]).size)}">${l}${M(LLM_IDS[v]).ready ? '' : ' ↓'}</button>`).join('')}</div>` },
    { n: 4, role: 'Punctuation & grammar', name: 'Built-in checker', meta: 'spacing, capitals, “i” → “I”, doubled words, end punctuation · no download', ms: L.check, col: '#ff8ad8', key: 'grammar', on: lay.grammar, model: null, opts: '' },
    { n: 5, role: 'Insert', name: 'Smart typing', meta: 'UI Automation · Docs-safe paste · search-box detection', ms: L.insert, col: '#7ef0dc', key: 'smart_insert', on: lay.smart_insert, model: null, opts: '' },
  ];
  const html = layers.map((x, i) => `<div class="layer" style="--i:${i}"><div class="rail"><div class="num ${x.on ? '' : 'off'}" style="--i:${i};background:${x.col};box-shadow:0 0 20px ${x.col}55">${x.n}</div>${i < 4 ? `<div class="conn" style="--i:${i};background:linear-gradient(${x.col},${layers[i + 1].col})"></div>` : ''}</div>
    <div class="card" style="${x.on ? '' : 'opacity:.6'}"><div class="grow"><div class="role" style="color:${x.col}">${x.role}</div><div class="name">${esc(x.name)}</div><div class="k n" style="margin-top:3px">${esc(x.meta)}${x.model ? ` · ${x.model.ready ? (x.model.loaded ? '<span style="color:var(--a1)">loaded</span>' : 'on disk') : '<span style="color:var(--warn)">not downloaded</span>'}` : ''}</div>${x.opts ? `<div class="mt12">${x.opts}</div>` : ''}${dlBlock(x.model)}</div>
      <div class="ms"><div class="v">${x.on && x.ms != null ? fmtMs(x.ms) : '—'}</div><div class="k">last run</div></div>${x.key ? tog(x.key, x.on) : tog('stt', true, 'locked')}</div></div>`).join('');
  const total = L.total || 0;
  const parts = [[L.stt, '#5ff5dc'], [L.speaker, '#ffcf6b'], [L.clean, '#9b7bff'], [L.check, '#ff8ad8'], [L.insert, '#7ef0dc']];
  const sum = parts.reduce((a, [v]) => a + (v || 0), 0) || 1;
  const disk = status.models.reduce((a, m) => a + (m.disk || 0), 0);
  const needed = ['stt', 'speaker', LLM_IDS[status.llm_size]].filter((id) => !M(id).ready);
  el.innerHTML = `
    <div class="head center"><div><div class="h2">Models</div><div class="sub">Your voice passes through these layers in order. Turn any off or pick a lighter one.</div></div>
      ${needed.length ? `<button class="btn" id="dlall">${icon('down')}Download what's needed · ${fmtBytes(needed.reduce((a, id) => a + M(id).size - (M(id).partial || 0), 0))}</button>` : '<span class="pillb teal">● Everything downloaded</span>'}</div>
    <div class="models-grid"><div>${html}</div>
    <div>
      <div class="card"><span class="h3">Running on</span><div class="row mt12" style="gap:10px">${icon('cpu', 'ic22')}<div style="font-size:20px;font-weight:800">${esc(status.compute)}</div></div>
        <div class="k n">${status.threads} threads · GPU acceleration isn't in this build yet, so everything runs on the processor.</div>
        <div class="k mt16">Disk · ${fmtBytes(disk)} of models</div><div class="prog mt8"><i style="width:${Math.min(100, (disk / 4e9) * 100).toFixed(0)}%;background:var(--line-strong)"></i></div></div>
      <div class="card mt16"><span class="h3">Total time</span><div class="big grad"><span data-count="${total}" data-suf=" ms">0</span></div><div class="k n">from letting go to text in the box (last dictation)</div>
        <div class="stackbar">${parts.map(([v, c], i) => `<i style="width:${(((v || 0) / sum) * 100).toFixed(1)}%;background:${c};animation-delay:${i * 80}ms"></i>`).join('')}</div></div>
      <div class="card mt16"><span class="h3">Everything stays on ${ctx.info?.platform === 'linux' ? 'this computer' : 'your PC'}</span><div class="k n mt8" style="line-height:1.5">No internet needed after download. No accounts, no paid APIs. Models are saved in<br><span class="selectable" style="word-break:break-all">${esc(status.models_dir)}</span></div>
        <div class="row mt12" style="gap:8px;flex-wrap:wrap">${status.models.filter((m) => m.ready).map((m) => `<button class="pillb" data-del="${m.id}" title="Delete to free ${fmtBytes(m.disk)}">${esc(m.name.split(' (')[0])} ${icon('trash')}</button>`).join('')}</div></div>
    </div></div>`;
  countAll(el);
  el.onclick = async (e) => {
    const t = e.target;
    const dl = t.closest('[data-dl]'); if (dl) { await ctx.call('model_download', { ids: [dl.dataset.dl] }); return render(el, ctx); }
    if (t.closest('#dlall')) { await ctx.call('model_download', { ids: needed }); return render(el, ctx); }
    if (t.closest('[data-cancel]')) { await ctx.call('model_cancel'); return; }
    const sp = t.closest('[data-speed]');
    if (sp) { await ctx.setSettings({ speed: sp.dataset.speed }); return render(el, ctx); }
    const sz = t.closest('[data-size]');
    if (sz) { await ctx.setSettings({ llm_size: sz.dataset.size }); if (!M(LLM_IDS[sz.dataset.size]).ready) await ctx.call('model_download', { ids: [LLM_IDS[sz.dataset.size]] }); return render(el, ctx); }
    const tg = t.closest('[data-tog]');
    if (tg && !tg.classList.contains('locked')) { const on = !tg.classList.contains('on'); tg.classList.toggle('on', on); await ctx.setSettings({ layers: { [tg.dataset.tog]: on } }); return setTimeout(() => render(el, ctx), 380); }
    const del = t.closest('[data-del]');
    if (del) { if (await confirmSheet('Delete this model?', 'You can download it again any time.', 'Delete', true)) { await ctx.call('model_delete', { id: del.dataset.del }); render(el, ctx); } }
  };
}

let pending = null;
export function onEvent(name, p) {
  if (name === 'model-progress') progress[p.id] = p;
  if (!elRef?.isConnected) return;
  if (name === 'model-progress') {
    if (p.phase === 'done' || p.phase === 'error' || p.phase === 'paused') { render(elRef, ctxRef); return; }
    // Update the bar in place (no re-render flicker).
    const m = status?.models.find((x) => x.id === p.id);
    const card = elRef.querySelector(`[data-dl="${p.id}"]`)?.closest('.card') || [...elRef.querySelectorAll('.layer .card')].find((c) => c.innerHTML.includes(esc(m?.name || '~')));
    const block = card?.querySelector('.dl');
    if (block && m) { const tmp = document.createElement('div'); tmp.innerHTML = dlBlock({ ...m, ready: false }); block.replaceWith(tmp.firstElementChild); }
    else if (!pending) pending = setTimeout(() => { pending = null; render(elRef, ctxRef); }, 400);
  }
  if (name === 'models-changed' || name === 'dictation') render(elRef, ctxRef);
}
export function destroy() { elRef = null; }
