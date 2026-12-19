// Voice training: read five sentences; the ring fills one fifth per sentence.
// Used on the Speakers page and in first-run onboarding.
import { esc, MIC, $ } from '../ui.js';

export const SENTENCES = [
  'The quick robot drove past seven orange cones before lunch.',
  'Please call Stella and ask her to bring these things from the store.',
  'My favorite part of the build was tuning the arm with a new ratchet.',
  'On Thursday we practiced autonomous routines until the batteries ran low.',
  'Halo, write this down exactly the way I say it, with commas and all.',
];
const C = 2 * Math.PI * 92;

export function mountEnroll(host, ctx, { name = '', isMe = false, speakerId = null, onDone, onCancel, title = 'Voice training' } = {}) {
  const st = { i: 0, rec: false, busy: false, name, msg: '' };
  let levelOff = null;
  ctx.call('enroll_cancel').catch(() => {});

  function draw() {
    const filled = st.i / SENTENCES.length;
    const done = st.i >= SENTENCES.length;
    host.innerHTML = `
      <div class="lbl">${esc(title)} · ${done ? 'done' : `line ${st.i + 1} of ${SENTENCES.length}`}</div>
      <div class="ring-wrap">
        <svg width="210" height="210"><circle cx="105" cy="105" r="92" fill="none" stroke="var(--chip)" stroke-width="10"/>
          <defs><linearGradient id="rg"><stop offset="0" stop-color="var(--a1)"/><stop offset="1" stop-color="var(--a2)"/></linearGradient></defs>
          <circle class="ring-fill" cx="105" cy="105" r="92" fill="none" stroke="url(#rg)" stroke-width="10" stroke-linecap="round" stroke-dasharray="${(C * filled).toFixed(1)} ${C.toFixed(1)}" transform="rotate(-90 105 105)"/></svg>
        <div class="orb ${st.rec ? '' : 'idle'}" id="orb">${done ? '<svg viewBox="0 0 24 24" fill="none" stroke="#0b0d1a" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg>' : MIC(st.rec ? '#0b0d1a' : 'currentColor')}</div>
      </div>
      ${done ? `<div class="h3" style="font-size:20px;margin-top:18px">Halo knows ${esc(st.name || 'this voice')} now</div><div class="k n mt8" style="max-width:360px">It keeps learning from every dictation, so it gets sharper the more you talk.</div>`
        : `<div class="k mt16">${st.rec ? 'Recording… read this out loud' : 'Read this out loud'}</div><div class="sentence">“${esc(SENTENCES[st.i])}”</div>`}
      <div class="dots">${SENTENCES.map((_, i) => `<i class="${i < st.i ? 'done' : i === st.i && !done ? 'cur' : ''}"></i>`).join('')}</div>
      ${st.msg ? `<div class="k mt12" style="color:var(--warn)">${esc(st.msg)}</div>` : ''}
      <div class="row mt22" style="justify-content:center">
        ${done ? '' : st.rec ? '<button class="btn" data-a="stop">Done with this line</button>' : `<button class="btn" data-a="rec" ${st.busy ? 'disabled' : ''}>${st.busy ? 'Listening back…' : st.i ? 'Record next line' : 'Start recording'}</button>`}
        ${!done && onCancel ? '<button class="btn ghost" data-a="cancel">Cancel</button>' : ''}
      </div>
      <div class="k n mt16">Halo keeps learning after this from every dictation you make.</div>`;
  }

  async function onClick(e) {
    const a = e.target.closest('[data-a]')?.dataset.a;
    if (!a) return;
    if (a === 'rec') {
      st.msg = '';
      try { await ctx.call('enroll_start'); } catch (err) { st.msg = String(err); draw(); return; }
      st.rec = true; draw();
    }
    if (a === 'stop') {
      st.rec = false; st.busy = true; draw();
      try {
        const r = await ctx.call('enroll_stop');
        if (r.ok) st.i++; else st.msg = r.reason;
      } catch (err) { st.msg = String(err); }
      st.busy = false;
      if (st.i >= SENTENCES.length) {
        try {
          const id = await ctx.call('enroll_finish', { name: st.name || 'Me', speaker_id: speakerId, is_me: isMe });
          draw(); onDone && onDone(id);
          return;
        } catch (err) { st.msg = String(err); st.i = SENTENCES.length - 1; }
      }
      draw();
    }
    if (a === 'cancel') { await ctx.call('enroll_cancel'); cleanup(); onCancel && onCancel(); }
  }

  host.addEventListener('click', onClick);
  ctx.on('halo://level', (v) => {
    const orb = $('#orb', host);
    if (orb && st.rec) orb.style.setProperty('--lvl', Math.min(1, v * 1.2).toFixed(3));
  }).then((off) => (levelOff = off));
  function cleanup() { host.removeEventListener('click', onClick); levelOff && levelOff(); }
  draw();
  return { cleanup, setName: (n) => (st.name = n) };
}
