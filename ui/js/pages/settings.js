import { esc, seg, wireSegs, layoutSegs, tog, icon, confirmSheet, $, $$ } from '../ui.js';
import { startRecording, stopRecording } from '../keyrec.js';
import { uplinkView, DISH } from '../uplink.js';

let ctxRef, elRef, testing = false;
const ACCENTS = [['aurora', 'linear-gradient(135deg,#5ff5dc,#9b7bff)'], ['ocean', 'linear-gradient(135deg,#6fd6ff,#6f7dff)'], ['ember', 'linear-gradient(135deg,#ffcf6b,#ff6f91)'], ['mono', 'linear-gradient(135deg,#e9ebf8,#9aa1c4)']];
const STYLE_OPTS = [['casual', 'Casual'], ['formal', 'Formal'], ['verbatim', 'Verbatim']];
const KNOWN_APPS = [['google-docs', 'Google Docs'], ['gmail', 'Gmail'], ['discord', 'Discord'], ['slack', 'Slack'], ['winword', 'Word'], ['outlook', 'Outlook'], ['notepad', 'Notepad'], ['code', 'VS Code'], ['chatgpt', 'ChatGPT'], ['whatsapp', 'WhatsApp'], ['teams', 'Teams'], ['notion', 'Notion'], ['chrome', 'Chrome (other sites)']];
const appName = (k) => (KNOWN_APPS.find(([x]) => x === k) || [k, k])[1];

const row = (t, d, ctl) => `<div class="set-row"><div class="t"><div style="font-weight:650">${t}</div>${d ? `<div class="d">${d}</div>` : ''}</div>${ctl}</div>`;

function uplinkRows(up, info) {
  if (!up) return row('Uplink', 'Not available in this build.', '');
  const v = uplinkView(up);
  const inc = up.phase === 'incoming' && up.incoming;
  const btn = !up.supported ? '' : v.action === 'install' ? '<button class="btn sm" data-uplink="install">Install and restart</button>'
    : `<button class="btn ghost sm" data-uplink="check" ${v.busy ? 'disabled' : ''}>Check uplink</button>`;
  const status = `<span class="row" style="gap:8px;display:inline-flex;align-items:center"><span class="dot ${v.dot}"></span><span id="upline">${esc(v.line)}</span></span>`;
  return `
      ${row(`<span class="row" style="gap:8px;display:inline-flex;align-items:center"><span style="width:16px;height:16px;display:inline-grid;color:var(--a1)">${DISH}</span>Halo ${esc(up.current || info.version)}</span>`, up.supported ? status : 'Updates install when Halo runs from its installer or AppImage.', btn)}
      ${v.pct != null ? `<div class="meter" style="margin:2px 0 12px"><i id="uppct" style="width:${v.pct}%"></i></div>` : ''}
      ${inc && up.incoming.notes ? `<div class="up-notes">${esc(up.incoming.notes)}</div><div style="height:12px"></div>` : ''}
      ${row('Check automatically', 'When Halo starts and every few hours. Nothing installs until you say so, and never in the middle of a dictation.', tog('uplink_auto', up.auto))}`;
}

export async function render(el, ctx) {
  ctxRef = ctx; elRef = el;
  const s = ctx.settings;
  const [mics, info, up] = await Promise.all([ctx.call('mic_list'), ctx.call('app_info'), ctx.call('uplink_status').catch(() => null)]);
  const styles = Object.entries(s.app_styles || {});
  const linux = info.platform === 'linux';
  const os = info.os || {};
  const portal = os.hotkey_backend === 'portal';
  const hkDesc = info.hook_error ? `<span style="color:var(--bad)">${esc(info.hook_error)}</span>`
    : portal ? `Your desktop keeps this shortcut. ${os.can_configure ? 'Press <b>Change</b> to pick another in its dialog.' : 'Change it in System Settings › Shortcuts (look for Halo).'}${os.releases_work === false ? ' Your desktop doesn\'t report letting go, so tap once to start and again to stop.' : ''}`
    : 'Press <b>Change</b>, then press the key (or combo) you want. Right Alt, Right Ctrl, F-keys and Caps Lock work well.';
  const linuxRows = !linux ? '' : `
    <div class="card set-sec" style="--i:9"><span class="lbl">Linux</span>
      ${row('Session', `${esc(os.session === 'wayland' ? 'Wayland' : 'X11')}${os.desktop ? ' · ' + esc(os.desktop) : ''} · pill: ${esc(os.overlay_mode || '')}`, '')}
      ${portal ? row('Typing permission', os.input_ready ? 'Halo can press Ctrl+V for you.' : `Not allowed yet${os.input_error ? ` (${esc(os.input_error)})` : ''}. Until then Halo copies your words and you press Ctrl+V.`, os.input_ready ? '' : '<button class="btn sm" id="allow">Allow typing</button>') : ''}
      ${row('Compatibility pill', os.session === 'wayland' ? 'A solid pill shown through XWayland. Try this if the pill is hidden, in the wrong place or leaves marks. Applies next time Halo starts.' : 'A solid pill with no see-through edges. Try this if the pill flickers or leaves marks on screen.', tog('linux_pill_compat', s.linux_pill_mode === 'compat' || s.linux_pill_mode === 'xwayland'))}
      ${os.atspi_error ? row('Field detection', `Unavailable (${esc(os.atspi_error)}). Halo pastes everywhere and can't spot search boxes.`, '') : ''}
    </div>`;
  el.innerHTML = `
    <div class="head center"><div><div class="h2">Settings</div><div class="sub">Halo ${esc(info.version)} · everything runs on this computer</div></div></div>
    <div class="stagger">
    <div class="card set-sec" style="--i:0"><span class="lbl">Hotkey</span>
      ${row(portal ? 'Dictation shortcut' : 'Hold-to-talk key', hkDesc, `<span class="key sm" id="hk">${esc(s.hotkey_label)}</span>${portal && !os.can_configure ? '' : '<button class="btn ghost sm" id="hkc">Change</button>'}`)}
      ${row('How it works', (s.mode === 'hold' ? 'Hold to talk, let go to insert. A quick tap goes hands-free until you press again.' : 'Tap once to start, tap again to stop.') + (portal ? ' Click the pill to stop or cancel.' : ' Esc cancels.'), seg('mode', [['hold', 'Hold'], ['toggle', 'Tap to toggle']], s.mode))}
    </div>
    <div class="card set-sec" style="--i:1"><span class="lbl">Microphone</span>
      ${row('Input device', '', `<select class="input" id="mic" style="width:300px"><option value="">${linux ? 'System' : 'Windows'} default${mics.default && mics.default !== 'default' ? ` (${esc(mics.default)})` : ''}</option>${mics.devices.map((d) => `<option ${s.mic === d ? 'selected' : ''}>${esc(d)}</option>`).join('')}</select>`)}
      ${row('Level', 'Talk and watch the bar. Aim for the middle.', `<div class="meter" style="width:220px"><i id="lvl"></i></div><button class="btn ghost sm" id="test">${testing ? 'Stop' : 'Test'}</button>`)}
    </div>
    <div class="card set-sec" style="--i:2"><span class="lbl">Writing style</span>
      ${row('Default style', 'Casual keeps it relaxed and drops a lone final period. Formal writes full sentences. Verbatim skips the cleanup model.', seg('default_style', STYLE_OPTS, s.default_style))}
      <div class="set-row" style="display:block"><div style="font-weight:650">Per-app styles</div><div class="d k n" style="margin-top:3px">Override the default for specific apps.</div>
        <div id="appstyles" class="mt8">${styles.map(([k, v]) => `<div class="appstyle"><span>${esc(appName(k))}</span><select class="input" data-app="${esc(k)}">${STYLE_OPTS.map(([o, l]) => `<option value="${o}" ${o === v ? 'selected' : ''}>${l}</option>`).join('')}</select><button class="link" data-rmapp="${esc(k)}">${icon('x')}</button></div>`).join('')}</div>
        <div class="row mt8"><select class="input" id="newapp" style="width:220px"><option value="">Add an app…</option>${KNOWN_APPS.filter(([k]) => !(k in (s.app_styles || {}))).map(([k, l]) => `<option value="${k}">${l}</option>`).join('')}</select></div></div>
      ${row('Typing speed', 'Used for “time saved”. The average is about 40 WPM.', `<input class="input" id="wpm" type="number" min="5" max="200" value="${Math.round(s.typing_wpm)}" style="width:90px"><span class="k">WPM</span>`)}
    </div>
    <div class="card set-sec" style="--i:3"><span class="lbl">Search boxes</span>
      ${row('When you dictate into a search box', 'Halo spots search fields and address bars (role, name, placeholder) and leaves out periods and commas.', seg('search_mode', [['strip', 'No punctuation, lowercase'], ['strip_keep_case', 'No punctuation'], ['off', 'Like any field']], s.search_mode))}
    </div>
    <div class="card set-sec" style="--i:4"><span class="lbl">The pill</span>
      ${row('Docked edge', 'Or just drag the pill: it snaps to the nearest edge and remembers where you left it.', seg('pill_edge', [['bottom', 'Bottom'], ['top', 'Top'], ['left', 'Left'], ['right', 'Right']], s.pill_edge))}
      ${row('Show the pill when idle', 'A small handle you can drag. Off: it only appears while you dictate.', tog('pill_idle', s.pill_idle))}
      ${row('Lock position', 'The pill never catches the mouse.', tog('pill_locked', s.pill_locked))}
    </div>
    <div class="card set-sec" style="--i:5"><span class="lbl">Appearance</span>
      ${row('Theme', '', seg('theme', [['dark', 'Dark'], ['light', 'Light'], ['system', 'System']], s.theme))}
      ${row('Accent', '', `<div class="swatches">${ACCENTS.map(([k, g]) => `<span class="swatch ${s.accent === k ? 'on' : ''}" data-accent="${k}" style="background:${g}" title="${k}"></span>`).join('')}</div>`)}
      ${row('Reduce motion', 'Turns off springs, slides and count-ups.', tog('reduce_motion', s.reduce_motion))}
    </div>
    <div class="card set-sec" style="--i:6"><span class="lbl">Privacy</span>
      ${row('Keep history for', '', `<select class="input" id="hist" style="width:180px">${[[0, 'Forever'], [365, '1 year'], [90, '90 days'], [30, '30 days'], [7, '7 days']].map(([v, l]) => `<option value="${v}" ${s.history_days === v ? 'selected' : ''}>${l}</option>`).join('')}</select>`)}
      ${row('Save audio of dictations', 'Lets you replay them in History. Off by default.', `${s.keep_audio ? `<select class="input" id="audd" style="width:150px">${[1, 7, 30].map((v) => `<option value="${v}" ${s.audio_days === v ? 'selected' : ''}>for ${v} day${v > 1 ? 's' : ''}</option>`).join('')}</select>` : ''}${tog('keep_audio', s.keep_audio)}`)}
      ${row('Restore the clipboard after pasting', 'Halo pastes into Google Docs and long text, then puts your clipboard back.', tog('restore_clipboard', s.restore_clipboard))}
      ${row('Clear history', 'Deletes every dictation and saved audio. Stats start over.', '<button class="btn danger sm" id="clear">Clear history</button>')}
    </div>
    <div class="card set-sec" style="--i:7"><span class="lbl">System</span>
      ${row('Your name', 'Used for the greeting.', `<input class="input" id="uname" value="${esc(s.user_name)}" style="width:220px">`)}
      ${row(linux ? 'Start when you log in' : 'Start with Windows', 'Halo starts quietly in the tray.', tog('autostart', s.autostart))}
      ${row('Data folder', `<span class="selectable">${esc(info.data_dir)}</span>`, '')}
      ${row('Set up again', 'Run the welcome steps again.', '<button class="btn ghost sm" id="onb">Run setup</button>')}
      ${row('Quit Halo', 'Closing the window keeps Halo in the tray.', '<button class="btn ghost sm" id="quit">Quit</button>')}
    </div>
    <div class="card set-sec" style="--i:8" id="uplink"><span class="lbl">Updates · Uplink</span>${uplinkRows(up, info)}</div>${linuxRows}</div>`;
  wireSegs(el, async (name, v) => {
    await ctx.setSettings({ [name]: v });
    if (name === 'mode' || name === 'theme') setTimeout(() => render(el, ctx), 300);
  });
  requestAnimationFrame(() => layoutSegs(el));

  $('#hkc', el)?.addEventListener('click', async () => {
    if (portal) { try { await ctx.call('hotkey_configure'); } catch (e) { ctx.toast(String(e)); } return; }
    // Recorded system-wide by the backend whichever window is in front, and
    // by this page too while Halo's window has the keys (keyrec.js). Esc cancels.
    await startRecording(ctx.call, $('#hk', el));
  });
  $('#allow', el)?.addEventListener('click', async () => { try { await ctx.call('input_permission_request'); ctx.toast('Halo can type for you now'); } catch (e) { ctx.toast(String(e)); } render(el, ctx); });
  $('#mic', el).addEventListener('change', async (e) => { await ctx.setSettings({ mic: e.target.value || null }); if (testing) { await ctx.call('mic_test_stop'); await ctx.call('mic_test_start', { device: e.target.value || null }); } });
  $('#test', el).addEventListener('click', async (e) => {
    testing = !testing; e.target.textContent = testing ? 'Stop' : 'Test';
    if (testing) { try { await ctx.call('mic_test_start', { device: s.mic || null }); } catch (err) { testing = false; e.target.textContent = 'Test'; ctx.toast(String(err)); } }
    else { await ctx.call('mic_test_stop'); $('#lvl', el).style.width = '0'; }
  });
  $('#wpm', el).addEventListener('change', (e) => ctx.setSettings({ typing_wpm: Math.max(5, Math.min(200, +e.target.value || 40)) }));
  $('#uname', el).addEventListener('change', (e) => ctx.setSettings({ user_name: e.target.value.trim() }));
  $('#hist', el).addEventListener('change', (e) => ctx.setSettings({ history_days: +e.target.value }));
  $('#audd', el)?.addEventListener('change', (e) => ctx.setSettings({ audio_days: +e.target.value }));
  $('#newapp', el).addEventListener('change', async (e) => { if (!e.target.value) return; await ctx.setSettings({ app_styles: { ...ctx.settings.app_styles, [e.target.value]: 'formal' } }); render(el, ctx); });
  $('#appstyles', el).addEventListener('change', (e) => { const a = e.target.dataset.app; if (a) ctx.setSettings({ app_styles: { ...ctx.settings.app_styles, [a]: e.target.value } }); });
  $('#clear', el).addEventListener('click', async () => { if (await confirmSheet('Clear all history?', 'Every dictation and saved recording will be deleted. This can’t be undone.', 'Clear history', true)) { await ctx.call('history_clear'); ctx.toast('History cleared'); } });
  $('#onb', el).addEventListener('click', async () => { const onb = await import('./onboarding.js'); onb.start(ctx, () => ctx.go('Home')); });
  $('#quit', el).addEventListener('click', () => ctx.call('app_quit'));
  el.onclick = async (e) => {
    const ub = e.target.closest('[data-uplink]');
    if (ub) {
      ub.disabled = true;
      if (ub.dataset.uplink === 'check') { await ctx.call('uplink_check').catch(() => {}); }
      else { ctx.call('uplink_install').catch((err) => ctx.toast(String(err))); }
      return;
    }
    const rm = e.target.closest('[data-rmapp]');
    if (rm) { const m = { ...ctx.settings.app_styles }; delete m[rm.dataset.rmapp]; await ctx.setSettings({ app_styles: m }); return render(el, ctx); }
    const sw = e.target.closest('[data-accent]');
    if (sw) { $$('.swatch', el).forEach((x) => x.classList.toggle('on', x === sw)); return ctx.setSettings({ accent: sw.dataset.accent }); }
    const t = e.target.closest('[data-tog]');
    if (t) {
      const on = !t.classList.contains('on'); t.classList.toggle('on', on);
      if (t.dataset.tog === 'linux_pill_compat') { await ctx.setSettings({ linux_pill_mode: on ? 'compat' : 'auto' }); if (os.session === 'wayland') ctx.toast('Restart Halo to apply'); return; }
      await ctx.setSettings({ [t.dataset.tog]: on });
      if (t.dataset.tog === 'keep_audio') render(el, ctx);
    }
  };
}

export function onEvent(name, p) {
  if (!elRef?.isConnected) return;
  if (name === 'uplink') {
    const card = $('#uplink', elRef);
    if (!card) return;
    // Progress ticks only move the bar; anything else redraws the card.
    const v = uplinkView(p), bar = $('#uppct', card);
    if (p.phase === 'receiving' && bar && v.pct != null) { bar.style.width = `${v.pct}%`; $('#upline', card).textContent = v.line; return; }
    card.innerHTML = `<span class="lbl">Updates · Uplink</span>${uplinkRows(p, ctxRef.info || {})}`;
  }
  if (name === 'level') { const l = $('#lvl', elRef); if (l) l.style.width = `${Math.round(Math.min(1, p) * 100)}%`; }
  if (name === 'hotkey') {
    stopRecording();
    const k = $('#hk', elRef);
    if (k) { k.textContent = p.label; k.classList.remove('capturing'); if (!p.cancelled) { k.classList.add('pressed'); setTimeout(() => k.classList.remove('pressed'), 300); } }
    if (!p.cancelled) ctxRef.toast(`Hotkey set to ${p.label}`);
  }
}
export function destroy() { if (testing) ctxRef?.call('mic_test_stop'); testing = false; stopRecording(ctxRef?.call); elRef = null; }
