import { esc, icon, tog, $ } from '../ui.js';

let ctxRef, elRef, tab = 'word';
const TABS = [['word', 'Custom words'], ['replace', 'Replacements'], ['command', 'Voice commands'], ['snippet', 'Snippets']];
const BUILTIN = [
  ['new line', 'Starts a new line (Shift+Enter in chat apps)'],
  ['new paragraph', 'Leaves a blank line'],
  ['scratch that', 'Deletes what you just said, back to the last sentence'],
  ['delete that', 'Same as scratch that'],
  ['all caps <word>', 'Types the next word in CAPITALS'],
];
const HELP = {
  word: 'Names, jargon and slang. Halo biases recognition toward these and the cleanup model spells them exactly. Assign a word to one voice, or leave it for everyone.',
  replace: 'Whenever Halo hears the left side, it types the right side instead. Matches whole words, ignores capitals.',
  command: 'Say a phrase to insert something. Built-in commands always work; add your own below. Use \\n for a line break.',
  snippet: 'Say a short trigger, get a longer block of text: your address, a sign-off, a template. Use \\n for line breaks.',
};

export async function render(el, ctx) {
  ctxRef = ctx; elRef = el;
  const [entries, spk] = await Promise.all([ctx.call('dict_list'), ctx.call('speakers_list')]);
  const speakers = spk.speakers;
  const who = (id) => (id == null ? 'Everyone' : speakers.find((s) => s.id === id)?.name || 'Everyone');
  const items = entries.filter((e) => e.kind === tab);
  const spSel = (id = '') => `<select class="input" data-f="speaker"><option value="">Everyone</option>${speakers.map((s) => `<option value="${s.id}" ${id === s.id ? 'selected' : ''}>${esc(s.name)}</option>`).join('')}</select>`;
  let body = '';
  if (tab === 'word') {
    body = `<div class="addform mt16" style="grid-template-columns:1fr 180px auto"><input class="input" id="k" placeholder="Add a word or name, e.g. VEXcode"><span>${spSel()}</span><button class="btn" id="add">${icon('plus')}Add</button></div>
      <div class="wordchips stagger-appear">${items.map((e, i) => `<span class="pillb" style="--i:${i};${e.enabled ? '' : 'opacity:.5'}" title="${esc(who(e.speaker_id))} · used ${e.uses}×">${esc(e.key)}${e.speaker_id != null ? ` <span class="muted" style="font-size:11px">· ${esc(who(e.speaker_id))}</span>` : ''}<button data-del="${e.id}">${icon('x')}</button></span>`).join('') || '<span class="k n">No custom words yet.</span>'}</div>`;
  } else {
    const [a, b] = tab === 'replace' ? ['When Halo hears', 'Type this'] : tab === 'command' ? ['Say', 'Inserts'] : ['Trigger', 'Expands to'];
    body = `<div class="addform mt16" style="grid-template-columns:1fr 1.4fr 160px auto"><input class="input" id="k" placeholder="${a}"><input class="input" id="v" placeholder="${b}"><span>${spSel()}</span><button class="btn" id="add">${icon('plus')}Add</button></div>
      ${tab === 'command' ? `<div class="card mt16" style="padding:8px 18px"><div class="dict-row hdr" style="grid-template-columns:1fr 2fr"><span>Built-in</span><span>What it does</span></div>${BUILTIN.map(([k, d]) => `<div class="dict-row" style="grid-template-columns:1fr 2fr"><b>“${esc(k)}”</b><span class="muted">${esc(d)}</span></div>`).join('')}</div>` : ''}
      <div class="card mt16 dict-table" style="padding:8px 18px"><div class="dict-row hdr"><span>${a}</span><span>${b}</span><span>Voice</span><span>Used</span><span></span></div>
      <div class="stagger">${items.map((e, i) => `<div class="dict-row" style="--i:${i}"><span class="ellipsis"><b>${esc(e.key)}</b></span><span class="ellipsis muted">${esc(e.value.replace(/\\n/g, ' ⏎ '))}</span><span class="row">${tog('en-' + e.id, e.enabled)}<span class="k n">${esc(who(e.speaker_id))}</span></span><span class="k n">${e.uses}×</span><span class="x" data-del="${e.id}">${icon('trash')}</span></div>`).join('') || '<div class="k n" style="padding:14px 4px">Nothing here yet.</div>'}</div></div>`;
  }
  el.innerHTML = `
    <div class="head center"><div><div class="h2">Dictionary</div><div class="sub">Teach Halo your words, shortcuts and commands.</div></div></div>
    <div class="tabs">${TABS.map(([v, l]) => `<button class="pillb ${v === tab ? 'on' : ''}" data-tab="${v}">${l} <span class="muted">${entries.filter((e) => e.kind === v).length + (v === 'command' ? BUILTIN.length : 0)}</span></button>`).join('')}</div>
    <div class="k n mt16" style="max-width:760px;line-height:1.5">${esc(HELP[tab])}</div>
    <div class="rise">${body}</div>`;

  const add = async () => {
    const k = $('#k', el).value.trim(); const v = $('#v', el)?.value ?? '';
    if (!k) return $('#k', el).focus();
    const sp = $('[data-f="speaker"]', el).value;
    try { await ctx.call('dict_save', { entry: { id: 0, kind: tab, key: k, value: v, speaker_id: sp ? +sp : null, enabled: true, uses: 0 } }); } catch (e) { return ctx.toast(String(e)); }
    render(el, ctx).then(() => $('#k', el)?.focus());
  };
  $('#add', el).addEventListener('click', add);
  el.querySelectorAll('#k, #v').forEach((i) => i.addEventListener('keydown', (e) => e.key === 'Enter' && add()));
  el.onclick = async (e) => {
    const t = e.target.closest('[data-tab]');
    if (t) { tab = t.dataset.tab; return render(el, ctx); }
    const d = e.target.closest('[data-del]');
    if (d) { await ctx.call('dict_delete', { id: +d.dataset.del }); return render(el, ctx); }
    const g = e.target.closest('[data-tog^="en-"]');
    if (g) {
      const id = +g.dataset.tog.slice(3); const en = entries.find((x) => x.id === id);
      g.classList.toggle('on'); en.enabled = g.classList.contains('on');
      await ctx.call('dict_save', { entry: en });
    }
  };
}
export function destroy() { elRef = null; }
