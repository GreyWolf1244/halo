// First run: welcome -> mic test -> hotkey -> voice enrollment -> model download -> first dictation.
// Model downloads start in the background right after the welcome step, so the
// small speaker model is ready by enrollment and the big ones overlap the rest.
import { esc, $ } from '../ui.js';
import { fmtBytes, fmtMs } from '../logic.js';
import { mountEnroll } from './enroll.js';
import { startRecording, stopRecording } from '../keyrec.js';

const STEPS = ['welcome', 'mic', 'hotkey', 'voice', 'models', 'first'];

export function start(ctx, onFinish) {
  const root = document.createElement('div');
  root.className = 'onb appear';
  root.innerHTML = `<div class="tbar" data-tauri-drag-region><div class="brand" data-tauri-drag-region><span class="logo"></span><span>Halo</span></div><div class="ctl"><button data-win="min"><svg viewBox="0 0 12 12"><path d="M1 6h10" stroke="currentColor" stroke-width="1.1"/></svg></button><button data-win="close" class="close"><svg viewBox="0 0 12 12"><path d="M1.5 1.5l9 9M10.5 1.5l-9 9" stroke="currentColor" stroke-width="1.1"/></svg></button></div></div>
    <div class="onb-steps">${STEPS.map(() => '<i></i>').join('')}</div><div class="onb-stage"></div>`;
  document.body.appendChild(root);
  root.querySelector('[data-win="min"]').onclick = () => ctx.call('window_minimize');
  root.querySelector('[data-win="close"]').onclick = () => ctx.call('window_close');
  const stage = $('.onb-stage', root);
  const st = { i: -1, name: ctx.settings.user_name || '', progress: {}, models: null, offs: [], enroll: null, testing: false };

  const listen = (evt, cb) => ctx.on(evt, cb).then((off) => st.offs.push(off));
  listen('halo://level', (v) => { const m = $('#olvl', root); if (m) m.style.width = `${Math.round(Math.min(1, v) * 100)}%`; });
  listen('halo://model-progress', (p) => { st.progress[p.id] = p; if (STEPS[st.i] === 'models') drawModels(); });
  listen('halo://models-changed', async () => { st.models = await ctx.call('models_status'); if (STEPS[st.i] === 'models') drawModels(); });
  listen('halo://hotkey', (h) => { stopRecording(); ctx.settings.hotkey_label = h.label; if (STEPS[st.i] === 'hotkey') show(st.i, true); });
  listen('halo://key', (k) => {
    const key = $('#okey', root); if (key) key.classList.toggle('pressed', !!k.down);
    const ok = $('#okeyok', root); if (ok && k.down) ok.textContent = 'Got it. That’s your key.';
  });
  listen('halo://state', (s) => {
    const f = $('#ofirst', root);
    if (f) f.textContent = s.phase === 'listening' ? 'Listening…' : s.phase === 'polishing' ? 'Polishing…' : s.phase === 'inserted' ? `Inserted ${s.words} words in ${fmtMs(s.ms)}. That’s it!` : s.phase === 'error' ? `${s.reason}. ${s.detail || ''}` : f.textContent;
    if (s.phase === 'inserted' && STEPS[st.i] === 'first') { const b = $('#ofinish', root); if (b) b.textContent = 'Finish'; }
  });

  function bar() { root.querySelectorAll('.onb-steps i').forEach((d, j) => { d.className = j < st.i ? 'done' : j === st.i ? 'cur' : ''; }); }

  function show(i, same = false) {
    const forward = i >= st.i;
    if (STEPS[st.i] === 'mic' && st.testing) { ctx.call('mic_test_stop'); st.testing = false; }
    if (STEPS[st.i] === 'voice' && st.enroll) { st.enroll.cleanup(); st.enroll = null; }
    if (STEPS[st.i] === 'hotkey' && i !== st.i) stopRecording(ctx.call);
    st.i = i; bar();
    const old = $('.onb-page', stage);
    if (old && !same) { old.classList.add(forward ? 'leave-l' : 'leave-r'); old.style.animation = `${forward ? 'slide-out-l' : 'slide-out-r'} 200ms var(--ease-out) both`; setTimeout(() => old.remove(), 200); } else old?.remove();
    const p = document.createElement('div');
    p.className = 'onb-page';
    p.style.animation = same ? 'none' : `${forward ? 'slide-in-r' : 'slide-in-l'} 560ms var(--spring) both`;
    stage.appendChild(p);
    STEP_RENDER[STEPS[i]](p);
  }
  const next = () => show(st.i + 1);
  const back = () => show(Math.max(0, st.i - 1));

  const STEP_RENDER = {
    welcome(p) {
      p.innerHTML = `<div class="hero-ring"></div><div class="h1">Welcome to Halo</div>
        <div class="sub">Hold a key, talk, let go, and polished text appears wherever you're typing. Speech recognition, cleanup and everything else run right here ${ctx.info?.platform === 'linux' ? 'on this computer' : 'on your PC'}.</div>
        <div class="box"><input class="input" id="oname" placeholder="What should Halo call you?" value="${esc(st.name)}"></div>
        <div class="onb-actions"><button class="btn" id="go">Get started</button></div>`;
      const name = $('#oname', p);
      // Put the caret in the name field now, and again whenever the window
      // gets the keyboard while this step is showing (on Linux the window
      // can be shown a moment before the desktop hands it the keyboard).
      const focusName = () => { if (STEPS[st.i] === 'welcome' && name.isConnected && document.activeElement !== name) name.focus({ preventScroll: true }); };
      focusName();
      setTimeout(focusName, 600); // after the slide-in
      window.addEventListener('focus', focusName);
      st.offs.push(() => window.removeEventListener('focus', focusName));
      let going = false;
      const go = async () => {
        if (going) return;
        going = true;
        try {
          st.name = name.value.trim();
          await ctx.setSettings({ user_name: st.name });
          // Start downloads now; they continue while you set up the rest.
          st.models = await ctx.call('models_status');
          const need = ['stt', 'speaker', 'llm-1.5b'].filter((id) => !st.models.models.find((m) => m.id === id).ready);
          if (need.length) ctx.call('model_download', { ids: need }).catch(() => {});
          next();
        } catch (e) {
          going = false;
          ctx.toast(String(e));
        }
      };
      $('#go', p).onclick = go;
      // Enter = Get started. (v0.1.2 used `onkeydown = (e) => e.key === 'Enter' && go()`,
      // which returns false for every other key, and a false return from an
      // on-handler cancels the keystroke: nothing could be typed here.)
      name.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); go(); } });
    },
    async mic(p) {
      const mics = await ctx.call('mic_list');
      p.innerHTML = `<div class="lbl">Step 2 · Microphone</div><div class="h1">Let's check your mic</div><div class="sub">Pick the microphone you'll talk into and say a few words. The bar should jump when you speak.</div>
        <div class="box"><select class="input" id="omic"><option value="">${ctx.info?.platform === 'linux' ? 'System' : 'Windows'} default${mics.default && mics.default !== 'default' ? ` (${esc(mics.default)})` : ''}</option>${mics.devices.map((d) => `<option ${ctx.settings.mic === d ? 'selected' : ''}>${esc(d)}</option>`).join('')}</select>
        <div class="meter mt16" style="height:14px;border-radius:7px"><i id="olvl"></i></div></div>
        <div class="onb-actions"><button class="btn ghost" id="b">Back</button><button class="btn" id="n">Sounds good</button></div>`;
      const startTest = async () => { try { await ctx.call('mic_test_stop'); await ctx.call('mic_test_start', { device: $('#omic', p).value || null }); st.testing = true; } catch (e) { ctx.toast(String(e)); } };
      $('#omic', p).onchange = async (e) => { await ctx.setSettings({ mic: e.target.value || null }); startTest(); };
      startTest();
      $('#b', p).onclick = back; $('#n', p).onclick = next;
    },
    hotkey(p) {
      if (ctx.info?.os?.hotkey_backend === 'portal') return portalHotkey(p);
      p.innerHTML = `<div class="lbl">Step 3 · Your key</div><div class="h1">Hold this key to talk</div>
        <div class="sub">Works in any app. Hold it while you talk and let go when you're done. A quick tap goes hands-free; Esc cancels.</div>
        <div style="margin-top:30px"><span class="key" id="okey" style="height:64px;font-size:22px;padding:0 26px">${esc(ctx.settings.hotkey_label || 'Right Alt')}</span></div>
        <div class="k mt22" id="okeyok">Try pressing it now.</div>
        <div class="onb-actions"><button class="btn ghost" id="b">Back</button><button class="btn ghost" id="c">Use a different key</button><button class="btn" id="n">Next</button></div>`;
      $('#c', p).onclick = () => startRecording(ctx.call, $('#okey', p));
      $('#b', p).onclick = back; $('#n', p).onclick = next;
    },
    async voice(p) {
      p.innerHTML = `<div class="card enroll" style="width:min(560px,100%);min-height:0;padding:26px 26px 22px" id="oenroll"></div><div class="onb-actions" style="margin-top:16px"><button class="btn ghost" id="b">Back</button><button class="btn ghost" id="s">Skip for now</button></div>`;
      $('#b', p).onclick = back; $('#s', p).onclick = next;
      const host = $('#oenroll', p);
      const ready = async () => (await ctx.call('models_status')).models.find((m) => m.id === 'speaker').ready;
      const mount = () => { st.enroll = mountEnroll(host, ctx, { name: st.name || 'Me', isMe: true, title: 'Step 4 · Teach Halo your voice', onDone: () => { $('#s', p).textContent = 'Next'; setTimeout(next, 1500); } }); };
      if (await ready()) mount();
      else {
        host.innerHTML = `<div class="lbl">Step 4 · Teach Halo your voice</div><div class="h3 mt16" style="font-size:18px">Getting the voice model ready…</div><div class="k n mt8">26 MB, just a moment.</div><div class="prog indet mt16" style="width:260px"><i></i></div>`;
        const t = setInterval(async () => { if (STEPS[st.i] !== 'voice') return clearInterval(t); if (await ready()) { clearInterval(t); mount(); } }, 1000);
      }
    },
    async models(p) {
      p.innerHTML = `<div class="lbl">Step 5 · Models</div><div class="h1">Downloading Halo's brain</div><div class="sub">One-time download. After this Halo works fully offline. You can keep going once speech recognition is ready; cleanup finishes in the background.</div><div class="box" id="omodels"></div>
        <div class="onb-actions"><button class="btn ghost" id="b">Back</button><button class="btn" id="n" disabled>Next</button></div>`;
      $('#b', p).onclick = back; $('#n', p).onclick = next;
      st.models = await ctx.call('models_status');
      drawModels();
    },
    first(p) {
      const key = ctx.settings.hotkey_label || 'Right Alt';
      p.innerHTML = `<div class="lbl">Step 6 · First dictation</div><div class="h1">Say something</div><div class="sub">Click in the box, then ${ctx.settings.mode === 'toggle' ? 'tap' : 'hold'} <b>${esc(key)}</b> and say: “Um, so this is my first dictation with Halo, and it's actually really fast.”</div>
        <div class="box"><textarea class="input" id="obox" style="min-height:120px;font-size:15px" placeholder="Your words land here…"></textarea><div class="k mt8" id="ofirst">Watch the pill at the bottom of your screen.</div></div>
        <div class="onb-actions"><button class="btn ghost" id="b">Back</button><button class="btn" id="ofinish">Skip and finish</button></div>`;
      setTimeout(() => {
        const box = $('#obox', p);
        box.focus();
        // CI UI test (HALO_DEBUG_KEYS): where the box is, so it can click into it.
        if (ctx.info?.debug_keys) {
          const r = box.getBoundingClientRect();
          ctx.call('debug_log', { msg: `obox ${Math.round(r.left)} ${Math.round(r.top)} ${Math.round(r.width)} ${Math.round(r.height)} dpr ${window.devicePixelRatio}` }).catch(() => {});
          box.addEventListener('input', () => ctx.call('debug_log', { msg: `obox value ${JSON.stringify(box.value)}` }).catch(() => {}));
        }
      }, 700);
      $('#b', p).onclick = back;
      $('#ofinish', p).onclick = finish;
    },
  };

  // Wayland: the desktop owns global shortcuts. It showed its own dialog when
  // Halo started; here we show what was picked and let the user change it.
  async function portalHotkey(p) {
    const os = (await ctx.call('app_info')).os || {};
    const label = ctx.settings.hotkey_label || 'Not set';
    const typing = os.input_ready ? '' : `<div class="k mt8" style="color:var(--warn)">Halo can't press keys for you yet, so text will be copied and you press Ctrl+V. <button class="link" id="oallow">Allow typing</button></div>`;
    p.innerHTML = `<div class="lbl">Step 3 · Your key</div><div class="h1">Your dictation shortcut</div>
      <div class="sub">Your desktop keeps Halo's shortcut. If it asked you to confirm one, that's it below. Hold it while you talk and let go when you're done${os.releases_work === false ? ' (if letting go does nothing, tap once to start and again to stop)' : ''}.</div>
      <div style="margin-top:30px"><span class="key" id="okey" style="height:64px;font-size:22px;padding:0 26px">${esc(label)}</span></div>
      <div class="k mt22" id="okeyok">Try pressing it now.</div>${typing}
      <div class="onb-actions"><button class="btn ghost" id="b">Back</button><button class="btn ghost" id="c">Change shortcut</button><button class="btn" id="n">Next</button></div>`;
    $('#c', p).onclick = async () => { try { await ctx.call('hotkey_configure'); } catch (e) { ctx.toast(String(e)); } };
    $('#oallow', p)?.addEventListener('click', async () => { try { await ctx.call('input_permission_request'); ctx.toast('Halo can type for you now'); show(st.i, true); } catch (e) { ctx.toast(String(e)); } });
    $('#b', p).onclick = back; $('#n', p).onclick = next;
  }

  function drawModels() {
    const host = $('#omodels', root);
    if (!host || !st.models) return;
    const rows = [['stt', 'Speech recognition', 'Parakeet TDT 0.6B'], ['speaker', 'Voice ID', 'ERes2Net'], ['llm-1.5b', 'Cleanup', 'Qwen 2.5 1.5B']];
    host.innerHTML = rows.map(([id, label, name]) => {
      const m = st.models.models.find((x) => x.id === id);
      const pr = st.progress[id];
      const done = m.ready || pr?.phase === 'done';
      const pct = done ? 100 : pr?.total ? Math.min(100, (pr.done / pr.total) * 100) : m.partial ? (m.partial / m.size) * 100 : 0;
      // Verify and unpack report real progress too (v0.2.1), so the bar keeps moving after the download.
      const sub = done ? 'Ready' : pr?.phase === 'verify' ? `Verifying… ${Math.floor(pct)}%` : pr?.phase === 'extract' ? `Unpacking… ${Math.floor(pct)}%` : pr?.phase === 'error' ? (pr.message || 'Failed') : pr?.phase === 'paused' ? 'Paused' : pr?.phase === 'download' ? `${fmtBytes(pr.done)} of ${fmtBytes(pr.total)}` : `${fmtBytes(m.size)} · waiting`;
      return `<div style="margin-top:16px"><div class="row" style="justify-content:space-between"><span style="font-weight:700">${label} <span class="k n">· ${name}</span></span><span class="k ${done ? 'up' : ''}">${esc(sub)}</span></div><div class="prog mt8"><i style="width:${pct.toFixed(1)}%"></i></div></div>`;
    }).join('') + (rows.some(([id]) => ['error', 'paused'].includes(st.progress[id]?.phase)) ? '<div class="row mt16" style="justify-content:center"><button class="btn ghost sm" id="retry">Retry download</button></div>' : '');
    const retry = $('#retry', host);
    if (retry) retry.onclick = () => { rows.forEach(([id]) => { if (['error', 'paused'].includes(st.progress[id]?.phase)) delete st.progress[id]; }); drawModels(); ctx.call('model_download', { ids: rows.map(([id]) => id).filter((id) => !st.models.models.find((m) => m.id === id).ready && st.progress[id]?.phase !== 'done') }).catch((e) => ctx.toast(String(e))); };
    const sttReady = st.models.models.find((m) => m.id === 'stt').ready || st.progress.stt?.phase === 'done';
    const n = $('#n', root); if (n) n.disabled = !sttReady;
  }

  async function finish() {
    await ctx.setSettings({ onboarded: true });
    st.offs.forEach((off) => off && off());
    if (st.testing) ctx.call('mic_test_stop');
    st.enroll?.cleanup();
    root.style.animation = 'fade-in 260ms ease reverse both';
    setTimeout(() => root.remove(), 260);
    onFinish && onFinish();
  }

  // Jump to a step (HALO_START_PAGE=onboarding:<step>, used by UI tests).
  ctx.onboardingStep = (name) => { const i = STEPS.indexOf(name); if (i >= 0 && root.isConnected) show(i); };
  show(0);
}
