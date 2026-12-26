import { esc, avatar, fingerprint, ago, menu, sheet, confirmSheet, tog, $ } from '../ui.js';
import { countAll } from '../motion.js';
import { mountEnroll } from './enroll.js';

let ctxRef, elRef, enroll = null;

function speakerCard(s, i) {
  const c2 = s.is_me ? 'var(--a2)' : '#9b7bff';
  const lvl = Math.round(s.progress * 100);
  return `<div class="card" data-sid="${s.id}" style="--i:${i};${s.is_me ? 'border-color:color-mix(in srgb, var(--a1) 30%, transparent)' : ''}">
    <div class="row" style="gap:20px;align-items:center">${fingerprint(s.id * 7 + 1, s.is_me ? '#5ff5dc' : s.color, c2, 112)}
      <div class="grow"><div class="row">${avatar(s.name, s.color, 34)}<div><div style="font-size:18px;font-weight:800">${esc(s.name)}</div><div class="k n">${s.is_me ? 'You · main voice' : `Last heard ${ago(s.last_used)}`}${s.style !== 'auto' ? ` · always ${esc(s.style)}` : ''}</div></div>
        <span class="grow"></span>${Date.now() - s.last_used < 10 * 60000 ? '<span class="pillb teal">● Active now</span>' : ''}<button class="btn ghost sm" data-menu="${s.id}">•••</button></div>
        <div class="trio"><div><div class="k">Learned from</div><div class="v"><span data-count="${Math.round(s.learned_min)}" data-suf=" min">0</span></div></div><div><div class="k">Dictations</div><div class="v"><span data-count="${s.dictations}">0</span></div></div><div><div class="k">Custom words</div><div class="v"><span data-count="${s.vocab.length}">0</span></div></div></div></div></div>
    <div class="mt16"><div class="row k" style="justify-content:space-between"><span>Getting used to ${s.is_me ? 'your' : 'their'} voice</span><span>${s.level >= 5 ? 'Level 5 of 5 · fully tuned' : `Level ${s.level} of 5 · ${Math.ceil(s.to_next_min)} min to next`}</span></div>
      <div class="prog mt8"><i style="width:${lvl}%"></i></div></div>
    <div class="row mt16" style="gap:8px;flex-wrap:wrap">${s.vocab.slice(0, 6).map((w) => `<span class="pillb">${esc(w)}</span>`).join('')}${s.vocab.length > 6 ? `<span class="pillb">+${s.vocab.length - 6} more</span>` : ''}${s.corrections ? `<span class="pillb teal">${s.corrections} learned fix${s.corrections === 1 ? '' : 'es'}</span>` : ''}
      <button class="pillb" data-addword="${s.id}">+ word</button></div></div>`;
}

function unknownCard(u, i, speakers) {
  return `<div class="card dashed" data-uid="${u.id}" style="--i:${i};border-color:rgba(255,207,107,.35)"><div class="row" style="gap:16px">${fingerprint(u.id * 13 + 5, '#ffcf6b', '#ff8a5c', 92)}
    <div class="grow"><div style="font-size:16px;font-weight:800">New voice heard</div><div class="k n" style="margin-top:4px">${u.count} dictation${u.count === 1 ? '' : 's'} · ${ago(u.last_ts)}</div>
      <div class="row mt12" style="gap:8px"><button class="btn" data-uname="${u.id}">Name this voice</button>${speakers.length ? `<button class="btn ghost" data-uthat="${u.id}">It's someone I added ▾</button>` : ''}<button class="btn ghost" data-uignore="${u.id}">Ignore</button></div></div></div></div>`;
}

const FOCUS_HINT = { relaxed: 'Drops only voices that are clearly someone else.', normal: 'The usual balance.', strict: "Drops anything that doesn't sound like you (may drop a quiet word)." };

function fmtSecs(s) {
  return s >= 90 ? `${Math.round(s / 60)} min` : `${Math.round(s)} s`;
}

function focusCard(f) {
  if (!f) return '';
  const level = f.level || 'normal';
  const line = f.enrolled ? 'Words from other voices nearby are left out.' : 'Add your voice to use this. Without it, Halo keeps the voice that talks the most.';
  const dropped = f.dropped_secs >= 1 ? ` · ${fmtSecs(f.dropped_secs)} of other voices left out so far` : '';
  return `<div class="card" id="focus" style="--i:0"><div class="row" style="gap:16px"><div class="grow"><div style="font-size:15px;font-weight:800">Focus on my voice</div><div class="k n" style="margin-top:3px">${esc(line)}</div></div>${tog('focus', f.on)}</div>
    ${f.on ? `<div class="row mt12" style="gap:6px;flex-wrap:wrap">${[['relaxed', 'Relaxed'], ['normal', 'Normal'], ['strict', 'Strict']].map(([v, l]) => `<button class="pillb ${level === v ? 'on' : ''}" data-focus-level="${v}">${l}</button>`).join('')}</div><div class="k n mt8">${esc(FOCUS_HINT[level] || '')}${esc(dropped)}</div>` : ''}</div>`;
}

export async function render(el, ctx) {
  ctxRef = ctx; elRef = el;
  const data = await ctx.call('speakers_list');
  const sp = data.speakers;
  el.innerHTML = `
    <div class="head center"><div><div class="h2">Speakers</div><div class="sub">Halo knows who's talking and uses each person's own words and style.</div></div>
      <div class="row"><span class="k">Auto-detect speaker</span>${tog('auto', data.auto)}</div></div>
    <div class="spk-grid">
      <div class="spk-col stagger" id="col">
        ${focusCard(data.focus)}
        ${sp.map(speakerCard).join('')}
        ${data.unknown.map((u, i) => unknownCard(u, sp.length + i, sp)).join('')}
        <div class="card dashed click row" id="add" style="gap:14px;--i:${sp.length + data.unknown.length}"><div style="width:52px;height:52px;border-radius:50%;display:grid;place-items:center;font-size:26px;background:var(--chip)">+</div><div><div style="font-size:15px;font-weight:800">Add a voice</div><div class="k n" style="margin-top:3px">For someone else who uses this computer. Takes about a minute.</div></div></div>
      </div>
      <div class="card enroll" id="enroll"></div>
    </div>`;
  countAll(el);
  showEnrollIntro(sp.length === 0);

  el.onclick = async (e) => {
    const t = e.target;
    if (t.closest('[data-tog="auto"]')) { const on = !t.closest('.tog').classList.contains('on'); t.closest('.tog').classList.toggle('on', on); ctx.setSettings({ auto_speaker: on }); }
    if (t.closest('[data-tog="focus"]')) { const on = !t.closest('.tog').classList.contains('on'); await ctx.setSettings({ focus_voice: on ? 'on' : 'off' }); return render(el, ctx); }
    const fl = t.closest('[data-focus-level]');
    if (fl) { await ctx.setSettings({ focus_level: fl.dataset.focusLevel }); return render(el, ctx); }
    if (t.closest('#add')) showEnrollIntro(false, true);
    const m = t.closest('[data-menu]');
    if (m) speakerMenu(m, sp.find((s) => s.id === +m.dataset.menu), sp);
    const aw = t.closest('[data-addword]');
    if (aw) addWord(+aw.dataset.addword);
    const un = t.closest('[data-uname]');
    if (un) nameVoice(+un.dataset.uname);
    const ut = t.closest('[data-uthat]');
    if (ut) menu(ut, sp.map((s) => ({ label: s.name, id: s.id })), async (it) => { await ctx.call('unknown_name', { id: +ut.dataset.uthat, name: null, into: it.id }); ctx.toast(`Added to ${it.label}'s voice profile`); render(el, ctx); });
    const ui = t.closest('[data-uignore]');
    if (ui) { await ctx.call('unknown_ignore', { id: +ui.dataset.uignore }); render(el, ctx); }
  };
}

function showEnrollIntro(first, focus) {
  const host = $('#enroll', elRef);
  enroll?.cleanup();
  enroll = null;
  host.innerHTML = `<div class="lbl">Voice training</div>
    <div class="ring-wrap"><svg width="210" height="210"><circle cx="105" cy="105" r="92" fill="none" stroke="var(--chip)" stroke-width="10"/></svg><div class="orb idle"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><rect x="9" y="3" width="6" height="11" rx="3" fill="currentColor"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3"/></svg></div></div>
    <div class="h3" style="font-size:20px;margin-top:10px">${first ? 'Teach Halo your voice' : 'Add a voice'}</div>
    <div class="k n mt8" style="max-width:380px">Read five short sentences. Halo learns how this person sounds, then picks them out automatically and uses their words and style.</div>
    <div class="box" style="width:100%;max-width:340px;margin-top:22px"><input class="input" id="ename" placeholder="Name (e.g. ${first ? 'Daniel' : 'Kyle'})" value=""></div>
    <label class="row mt12 k n" style="gap:8px"><input type="checkbox" id="eme" ${first ? 'checked' : ''}> This is me</label>
    <div class="row mt22" style="justify-content:center"><button class="btn" id="estart">Start voice training</button></div>`;
  if (focus) setTimeout(() => $('#ename', host)?.focus(), 50);
  $('#estart', host).addEventListener('click', () => {
    const name = $('#ename', host).value.trim() || (first ? 'Me' : 'New speaker');
    const isMe = $('#eme', host).checked;
    host.classList.remove('appear'); void host.offsetWidth; host.classList.add('appear');
    enroll = mountEnroll(host, ctxRef, { name, isMe, onDone: () => { ctxRef.toast(`${name}'s voice is ready`); setTimeout(() => render(elRef, ctxRef), 1600); }, onCancel: () => showEnrollIntro(first) });
  });
}

function speakerMenu(btn, s, all) {
  const items = [
    { label: 'Rename', a: 'rename' },
    { label: 'Retrain voice', a: 'retrain' },
    '-',
    { label: 'Style: follow app', a: 'style', v: 'auto', on: s.style === 'auto' },
    { label: 'Style: always casual', a: 'style', v: 'casual', on: s.style === 'casual' },
    { label: 'Style: always formal', a: 'style', v: 'formal', on: s.style === 'formal' },
    { label: 'Style: verbatim', a: 'style', v: 'verbatim', on: s.style === 'verbatim' },
    '-',
    ...(s.is_me ? [] : [{ label: 'This is me', a: 'me' }]),
    ...all.filter((x) => x.id !== s.id).map((x) => ({ label: `Merge into ${x.name}`, a: 'merge', into: x.id })),
    { label: 'Delete voice', a: 'delete' },
  ];
  menu(btn, items, async (it) => {
    const ctx = ctxRef;
    if (it.a === 'rename') {
      sheet(`<div class="h3" style="font-size:18px">Rename</div><input class="input mt16" id="rn" value="${esc(s.name)}"><div class="row mt16" style="justify-content:flex-end"><button class="btn ghost" data-close>Cancel</button><button class="btn" id="rnok">Save</button></div>`, {
        onMount: (el, close) => { const i = $('#rn', el); i.focus(); i.select(); $('#rnok', el).addEventListener('click', async () => { await ctx.call('speaker_rename', { id: s.id, name: i.value }); close(); render(elRef, ctx); }); },
      });
    }
    if (it.a === 'retrain') {
      const host = $('#enroll', elRef);
      enroll?.cleanup();
      enroll = mountEnroll(host, ctx, { name: s.name, speakerId: s.id, title: `Retrain ${s.name}`, onDone: () => setTimeout(() => render(elRef, ctx), 1400), onCancel: () => showEnrollIntro(false) });
    }
    if (it.a === 'style') { await ctx.call('speaker_style', { id: s.id, style: it.v }); render(elRef, ctx); }
    if (it.a === 'me') { await ctx.call('speaker_set_me', { id: s.id }); render(elRef, ctx); }
    if (it.a === 'merge') { if (await confirmSheet(`Merge ${s.name}?`, 'Their dictations, words and voice samples move into the other profile.', 'Merge')) { await ctx.call('speaker_merge', { from: s.id, into: it.into }); render(elRef, ctx); } }
    if (it.a === 'delete') { if (await confirmSheet(`Delete ${s.name}'s voice?`, 'Their dictations stay in History without a name.', 'Delete', true)) { await ctx.call('speaker_delete', { id: s.id }); render(elRef, ctx); } }
  });
}

function nameVoice(uid) {
  sheet(`<div class="h3" style="font-size:18px">Who is this?</div><div class="sub">Halo will recognise them next time and keep their words separate.</div><input class="input mt16" id="nv" placeholder="Name"><div class="row mt16" style="justify-content:flex-end"><button class="btn ghost" data-close>Cancel</button><button class="btn" id="nvok">Save</button></div>`, {
    onMount: (el, close) => { const i = $('#nv', el); i.focus(); $('#nvok', el).addEventListener('click', async () => { await ctxRef.call('unknown_name', { id: uid, name: i.value, into: null }); close(); ctxRef.toast(`Say hi to ${i.value || 'them'}`); render(elRef, ctxRef); }); },
  });
}

function addWord(sid) {
  sheet(`<div class="h3" style="font-size:18px">Add a word for this voice</div><div class="sub">Names, slang and jargon Halo should always spell this way when they talk.</div><input class="input mt16" id="aw" placeholder="e.g. VEXcode"><div class="row mt16" style="justify-content:flex-end"><button class="btn ghost" data-close>Cancel</button><button class="btn" id="awok">Add</button></div>`, {
    onMount: (el, close) => { const i = $('#aw', el); i.focus(); $('#awok', el).addEventListener('click', async () => { if (!i.value.trim()) return; await ctxRef.call('dict_save', { entry: { id: 0, kind: 'word', key: i.value.trim(), value: '', speaker_id: sid, enabled: true, uses: 0 } }); close(); render(elRef, ctxRef); }); },
  });
}

export function destroy() { enroll?.cleanup(); enroll = null; ctxRef?.call('enroll_cancel').catch(() => {}); elRef = null; }
