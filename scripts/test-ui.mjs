// UI logic tests (no browser needed): word diff, stats math (JS twin of
// halo-core), pill edge geometry, spring easing generation.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { diffWords, diffSummary, computeStats, nearestEdge, pillRect, edgePos, fmtMinutes, fmtMs, weekday, wordCount } from '../ui/js/logic.js';
import { springCurve } from '../ui/js/motion.js';
import { codeToVk, createKeyRecorder, attachKeyRecorder, MOD_CTRL, MOD_ALT } from '../ui/js/keyrec.js';
import { createDictKey, attachDictKey } from '../ui/js/dictkey.js';
import { uplinkView, noticeFor } from '../ui/js/uplink.js';

let n = 0;
const t = (name, fn) => { fn(); n++; console.log('ok -', name); };

t('diff + summary', () => {
  const ops = diffWords('so um our routine like starts', 'Our routine starts');
  assert.deepEqual(ops.map((o) => o.op), ['del', 'del', 'del', 'ins', 'eq', 'del', 'eq']);
  assert.deepEqual(diffSummary(ops), { fixes: 1, fillers: 2, removed: 4 });
  assert.equal(wordCount('Hello, world — 42 !'), 3);
});

t('stats math matches halo-core', () => {
  const today = 20441;
  const row = (day, words, dur, app) => ({ day, hour: 9, app, speaker: 'Daniel', words, duration_ms: dur, total_ms: 600, fillers: [], final_text: 'robot intake robot', change_rate: 0, edited_words: null });
  const s = computeStats([row(today, 140, 60000, 'Docs'), row(today, 60, 30000, 'Discord'), row(today - 1, 100, 40000, 'Docs')], today, null, 40);
  assert.equal(s.total_words, 300);
  assert.ok(Math.abs(s.avg_wpm - 300 / (130 / 60)) < 1e-9);
  assert.ok(Math.abs(s.time_saved_min - (7.5 - 131.8 / 60)) < 1e-9);
  assert.deepEqual(s.by_app[0], { label: 'Docs', count: 240, pct: 80 });
  assert.equal(s.heatmap.length, 140);
  assert.equal(s.streak, 2);
  assert.equal(weekday(20441), 4);
});

t('pill docking geometry', () => {
  assert.equal(nearestEdge(10, 500, 1920, 1040), 'left');
  assert.equal(nearestEdge(1900, 30, 1920, 1040), 'right'); // corner: closer edge wins
  assert.equal(nearestEdge(960, 1030, 1920, 1040), 'bottom');
  assert.deepEqual(pillRect('bottom', 0.5, 1920, 1040, { w: 330, h: 58 }), { x: 795, y: 968, w: 330, h: 58 });
  assert.deepEqual(pillRect('left', 0.5, 1920, 1040, { w: 58, h: 280 }), { x: 14, y: 380, w: 58, h: 280 });
  assert.equal(pillRect('right', 0, 1920, 1040, { w: 58, h: 280 }).y, 14); // clamped to the margin
  assert.equal(edgePos('top', 480, 5, 1920, 1040), 0.25);
});

t('spring easing', () => {
  const c = springCurve({ stiffness: 220, damping: 24 });
  assert.ok(c.easing.startsWith('linear(0'));
  assert.ok(c.duration > 300 && c.duration < 2000);
  const pts = c.easing.slice(7, -1).split(',').map(Number);
  assert.equal(pts[pts.length - 1], 1);
  assert.ok(Math.max(...pts) > 1 && Math.max(...pts) < 1.1, 'a hint of overshoot, not bouncy');
});

t('formatters', () => {
  assert.equal(fmtMinutes(23.2), '23 min');
  assert.equal(fmtMinutes(564), '9.4 h');
  assert.equal(fmtMs(420), '420 ms');
  assert.equal(fmtMs(1100), '1.1 s');
});

t('no on-handler swallows keystrokes (v0.1.2 onboarding name field bug)', () => {
  // `el.onkeydown = (e) => e.key === 'Enter' && go()` returns false for every
  // other key, and a false return from an on-handler cancels the event: the
  // field can't be typed into. Handlers for key/input events must not return
  // a boolean expression.
  const dir = new URL('../ui/js/', import.meta.url);
  const files = [];
  const walk = (u) => { for (const e of readdirSync(u, { withFileTypes: true })) { const c = new URL(e.name + (e.isDirectory() ? '/' : ''), u); e.isDirectory() ? walk(c) : e.name.endsWith('.js') && files.push(c); } };
  walk(dir);
  const bad = [];
  const re = /\.on(keydown|keypress|keyup|beforeinput|input|paste|compositionstart)\s*=\s*(\([^)]*\)|\w+)\s*=>\s*(?!\{)[^;\n]*(&&|\|\||===|!==|==|!=|\bfalse\b)/;
  for (const f of files) readFileSync(f, 'utf8').split('\n').forEach((line, i) => { if (re.test(line)) bad.push(`${f.pathname.split('/ui/')[1]}:${i + 1}: ${line.trim()}`); });
  assert.deepEqual(bad, [], 'key handlers that may return false:\n' + bad.join('\n'));
  // And the pattern itself is caught.
  assert.ok(re.test("$('#oname', p).onkeydown = (e) => e.key === 'Enter' && go();"));
  assert.ok(!re.test("name.addEventListener('keydown', (e) => { if (e.key === 'Enter') go(); });"));
});

// v0.1.4: "Change" only recorded the new key while Halo's window was NOT
// focused (Windows). The page now records keys itself too (keyrec.js).
const ev = (type, code, o = {}) => { const e = { type, code, repeat: false, ctrlKey: false, shiftKey: false, altKey: false, metaKey: false, prevented: false, stopped: false, ...o }; e.preventDefault = () => { e.prevented = true; }; e.stopPropagation = () => { e.stopped = true; }; return e; };
const recorder = () => { const out = []; const r = createKeyRecorder({ record: (vk, mods) => out.push(['rec', vk, mods]), cancel: () => out.push(['cancel']) }); return { r, out }; };

t('key recording: codes map to the backend\'s virtual keys', () => {
  assert.equal(codeToVk('AltLeft'), 0xa4);
  assert.equal(codeToVk('AltRight'), 0xa5);
  assert.equal(codeToVk('ControlRight'), 0xa3);
  assert.equal(codeToVk('F1'), 0x70);
  assert.equal(codeToVk('F8'), 0x77);
  assert.equal(codeToVk('F24'), 0x87);
  assert.equal(codeToVk('F25'), 0);
  assert.equal(codeToVk('KeyQ'), 0x51);
  assert.equal(codeToVk('Digit7'), 0x37);
  assert.equal(codeToVk('Numpad3'), 0x63);
  assert.equal(codeToVk('CapsLock'), 0x14);
  assert.equal(codeToVk('Backquote'), 0xc0);
  assert.equal(codeToVk('Unidentified'), 0);
});

t('key recording: a plain key, swallowed, once', () => {
  const { r, out } = recorder();
  const d = ev('keydown', 'F8');
  assert.equal(r.onKey(d), true);
  assert.ok(d.prevented && d.stopped, 'the key must not reach the page or WebView2');
  assert.deepEqual(out, [['rec', 0x77, 0]]);
  assert.equal(r.active, false);
  assert.equal(r.onKey(ev('keydown', 'F9')), false, 'done after one key');
  assert.deepEqual(out, [['rec', 0x77, 0]]);
});

t('key recording: Left Alt alone (recorded on release, Alt swallowed both ways)', () => {
  const { r, out } = recorder();
  const d = ev('keydown', 'AltLeft', { altKey: true });
  assert.equal(r.onKey(d), true); assert.ok(d.prevented);
  assert.deepEqual(out, []);
  assert.equal(r.onKey(ev('keydown', 'AltLeft', { altKey: true, repeat: true })), true);
  const u = ev('keyup', 'AltLeft');
  assert.equal(r.onKey(u), true); assert.ok(u.prevented, 'Alt up swallowed: no menu');
  assert.deepEqual(out, [['rec', 0xa4, 0]]);
});

t('key recording: AltGr (Ctrl + Right Alt) records Right Alt; combos keep their modifiers', () => {
  let { r, out } = recorder();
  r.onKey(ev('keydown', 'ControlLeft', { ctrlKey: true }));
  r.onKey(ev('keydown', 'AltRight', { ctrlKey: true, altKey: true }));
  r.onKey(ev('keyup', 'AltRight', { ctrlKey: true }));
  assert.deepEqual(out, [['rec', 0xa5, 0]]);
  ({ r, out } = recorder());
  r.onKey(ev('keydown', 'ControlLeft', { ctrlKey: true }));
  r.onKey(ev('keydown', 'Space', { ctrlKey: true }));
  assert.deepEqual(out, [['rec', 0x20, MOD_CTRL]]);
  ({ r, out } = recorder());
  r.onKey(ev('keydown', 'AltLeft', { altKey: true }));
  r.onKey(ev('keydown', 'KeyD', { altKey: true }));
  assert.deepEqual(out, [['rec', 0x44, MOD_ALT]]);
});

t('key recording: Esc cancels and is not recorded; unknown keys are ignored', () => {
  let { r, out } = recorder();
  assert.equal(r.onKey(ev('keydown', 'Escape')), true);
  assert.deepEqual(out, [['cancel']]);
  assert.equal(r.active, false);
  ({ r, out } = recorder());
  assert.equal(r.onKey(ev('keydown', 'Unidentified')), true);
  assert.equal(r.active, true);
  r.stop();
  assert.equal(r.onKey(ev('keydown', 'F8')), false, 'stopped when the backend recorded the key itself');
  assert.deepEqual(out, []);
});

t('key recording: wired to the window in the capture phase, key-ups after it swallowed', () => {
  const L = { keydown: [], keyup: [] };
  const win = { addEventListener: (t, h, cap) => { assert.equal(cap, true); L[t].push(h); }, removeEventListener: (t, h) => { L[t] = L[t].filter((x) => x !== h); } };
  const out = [];
  const rec = attachKeyRecorder(win, { record: (vk, m) => out.push([vk, m]), cancel: () => {} });
  const d = ev('keydown', 'F9'); L.keydown.forEach((h) => h(d));
  assert.deepEqual(out, [[0x78, 0]]);
  const u = ev('keyup', 'F9'); L.keyup.forEach((h) => h(u));
  assert.ok(u.prevented, 'the recorded key\'s release is swallowed too');
  rec.detach();
  assert.equal(L.keydown.length + L.keyup.length, 0);
});

t('settings + onboarding record keys through keyrec (not only the backend)', () => {
  for (const f of ['../ui/js/pages/settings.js', '../ui/js/pages/onboarding.js']) {
    const src = readFileSync(new URL(f, import.meta.url), 'utf8');
    assert.ok(/startRecording\(ctx\.call/.test(src), `${f} starts recording through keyrec`);
    assert.ok(/stopRecording\(/.test(src), `${f} stops recording`);
    assert.ok(!/hotkey_capture', \{ on: true \}/.test(src), `${f} must not call hotkey_capture directly`);
  }
});

t('dictation key from Halo\'s own page (Windows fallback)', () => {
  const ev = (type, code, o = {}) => { const e = { type, code, repeat: false, ctrlKey: false, shiftKey: false, altKey: false, metaKey: false, prevented: 0, preventDefault() { this.prevented++; }, stopPropagation() {}, ...o }; return e; };
  let sent = [];
  let key = { vk: 0xa5, mods: 0, paused: false };
  let recording = false, listening = false;
  const dk = createDictKey({ send: (a) => sent.push(a), getKey: () => key, isRecording: () => recording, isListening: () => listening });
  // Right Alt down/up: one down, auto-repeat ignored, one up, Alt swallowed both ways (no menu).
  const d = ev('keydown', 'AltRight', { altKey: true });
  assert.equal(dk.onKey(d), true); assert.equal(d.prevented, 1);
  assert.equal(dk.onKey(ev('keydown', 'AltRight', { altKey: true, repeat: true })), true);
  const u = ev('keyup', 'AltRight');
  assert.equal(dk.onKey(u), true); assert.equal(u.prevented, 1);
  assert.deepEqual(sent, ['down', 'up']);
  // Other keys pass through untouched; a stray key-up sends nothing.
  sent = [];
  const a = ev('keydown', 'KeyA');
  assert.equal(dk.onKey(a), false); assert.equal(a.prevented, 0);
  assert.equal(dk.onKey(ev('keyup', 'AltRight')), true);
  assert.deepEqual(sent, []);
  // Losing focus mid-press releases (never stuck listening); a second blur does nothing.
  dk.onKey(ev('keydown', 'AltRight', { altKey: true }));
  dk.onBlur(); dk.onBlur();
  assert.deepEqual(sent, ['down', 'up']);
  assert.equal(dk.pressed, false);
  // Esc cancels only while dictating, and is swallowed then.
  sent = [];
  const e1 = ev('keydown', 'Escape');
  assert.equal(dk.onKey(e1), false); assert.equal(e1.prevented, 0);
  listening = true;
  const e2 = ev('keydown', 'Escape');
  assert.equal(dk.onKey(e2), true); assert.equal(e2.prevented, 1);
  assert.deepEqual(sent, ['cancel']);
  listening = false;
  // Recording a new key: the page's recorder owns keys, nothing is sent.
  sent = []; recording = true;
  assert.equal(dk.onKey(ev('keydown', 'AltRight', { altKey: true })), false);
  recording = false;
  assert.deepEqual(sent, []);
  // Combos: Ctrl+F9 needs Ctrl; paused does nothing.
  key = { vk: 0x78, mods: MOD_CTRL };
  assert.equal(dk.onKey(ev('keydown', 'F9')), false);
  dk.onKey(ev('keydown', 'F9', { ctrlKey: true })); dk.onKey(ev('keyup', 'F9'));
  assert.deepEqual(sent, ['down', 'up']);
  sent = []; key = { vk: 0xa5, mods: 0, paused: true };
  assert.equal(dk.onKey(ev('keydown', 'AltRight', { altKey: true })), false);
  assert.deepEqual(sent, []);
  // Wiring: capture-phase listeners, blur and hidden release, detach removes all.
  const L = {}; const add = (t) => (n, f, c) => { (L[t + n] ||= []).push([f, c]); }; const rm = (t) => (n, f) => { L[t + n] = (L[t + n] || []).filter(([g]) => g !== f); };
  const win = { addEventListener: add('w'), removeEventListener: rm('w') };
  const doc = { visibilityState: 'visible', addEventListener: add('d'), removeEventListener: rm('d') };
  sent = []; key = { vk: 0xa5, mods: 0 };
  const w = attachDictKey(win, doc, { send: (x) => sent.push(x), getKey: () => key });
  assert.equal(L.wkeydown[0][1], true); assert.equal(L.wkeyup[0][1], true);
  L.wkeydown[0][0](ev('keydown', 'AltRight', { altKey: true }));
  doc.visibilityState = 'hidden'; L.dvisibilitychange[0][0]();
  assert.deepEqual(sent, ['down', 'up']);
  w.detach();
  assert.equal(L.wkeydown.length + L.wkeyup.length + L.wblur.length + L.dvisibilitychange.length, 0);
});

t('the main window forwards the dictation key only where the backend asks (page_keys)', () => {
  const src = readFileSync(new URL('../ui/js/app.js', import.meta.url), 'utf8');
  assert.ok(/if \(ctx\.info\?\.page_keys\)[\s\S]{0,400}attachDictKey\(window, document/.test(src));
  assert.ok(/call\('dictation_key', \{ action \}\)/.test(src));
});

t('Models > Clean up: Speed / Balanced / Quality row from existing pill buttons, no clash with model sizes', () => {
  const src = readFileSync(new URL('../ui/js/pages/models.js', import.meta.url), 'utf8');
  for (const v of ['auto', 'speed', 'balanced', 'quality']) assert.ok(src.includes(`['${v}', '`), v);
  assert.ok(/class="pillb \$\{[^}]*\}" data-speed=/.test(src), 'speed buttons are pillb');
  assert.ok(src.includes("setSettings({ speed: sp.dataset.speed })"));
  assert.ok(src.includes("['1.5b', 'Standard']") && !src.includes("['1.5b', 'Balanced']"), 'one Balanced per card');
});

t('model downloads: verify/unpack show a moving bar, errors and pauses offer Retry (v0.2.1)', () => {
  const models = readFileSync(new URL('../ui/js/pages/models.js', import.meta.url), 'utf8');
  const onb = readFileSync(new URL('../ui/js/pages/onboarding.js', import.meta.url), 'utf8');
  for (const src of [models, onb]) {
    assert.ok(src.includes("'Verifying…'") || src.includes('`Verifying… ${'), 'Verifying label');
    assert.ok(src.includes("'Unpacking…'") || src.includes('`Unpacking… ${'), 'Unpacking label');
  }
  assert.ok(!/indet[^\n]*extract|extract[^\n]*indet/.test(models), 'unpack is a real bar, not the indeterminate one');
  assert.ok(/\? `Retry/.test(models), 'Models shows Retry after an error');
  assert.ok(onb.includes("['error', 'paused'].includes(st.progress[id]?.phase)"), 'onboarding offers Retry after an error or pause');
  assert.ok(/progress\[m\.id\][\s\S]{0,200}delete progress\[m\.id\]/.test(models), 'stale progress is dropped on render');
});

t('Uplink wording and notice rules', () => {
  const inc = { version: '0.1.9', notes: 'x' };
  const base = { current: '0.1.8', supported: true, skipped: '', incoming: null, progress: null, error: null };
  assert.equal(uplinkView({ ...base, phase: 'current' }).action, 'check');
  assert.equal(uplinkView({ ...base, phase: 'incoming', incoming: inc }).line, 'Incoming transmission · Halo 0.1.9');
  assert.equal(uplinkView({ ...base, phase: 'incoming', incoming: inc }).action, 'install');
  assert.equal(uplinkView({ ...base, phase: 'receiving', incoming: inc, progress: 0.42 }).line, 'Receiving… 42%');
  assert.equal(uplinkView({ ...base, phase: 'receiving', incoming: inc, progress: 0.42 }).action, null);
  assert.match(uplinkView({ ...base, phase: 'waiting', incoming: inc }).line, /finish dictating/);
  assert.match(uplinkView({ ...base, phase: 'received', incoming: inc }).line, /^Received/);
  assert.equal(noticeFor({ ...base, phase: 'incoming', incoming: inc }, null), true);
  assert.equal(noticeFor({ ...base, phase: 'incoming', incoming: inc, skipped: '0.1.9' }, null), false, 'Later hides it for that version');
  assert.equal(noticeFor({ ...base, phase: 'incoming', incoming: inc }, '0.1.9'), false);
  assert.equal(noticeFor({ ...base, phase: 'incoming', incoming: { version: '0.2.0' }, skipped: '0.1.9' }, null), true, 'a newer version shows again');
  assert.equal(noticeFor({ ...base, phase: 'current' }, null), false);
  assert.equal(noticeFor({ ...base, phase: 'incoming', incoming: inc, supported: false }, null), false);
  // Settings has the card, the toggle and the button; the backend registers its commands.
  const set = readFileSync(new URL('../ui/js/pages/settings.js', import.meta.url), 'utf8');
  assert.ok(set.includes('Check uplink') && set.includes("tog('uplink_auto'") && set.includes('data-uplink="install"'));
  const lib = readFileSync(new URL('../src-tauri/src/lib.rs', import.meta.url), 'utf8');
  for (const c of ['uplink_status', 'uplink_check', 'uplink_install', 'uplink_later']) assert.ok(lib.includes(`uplink::${c}`), c);
  // Never installs mid-take.
  const up = readFileSync(new URL('../src-tauri/src/uplink.rs', import.meta.url), 'utf8');
  assert.ok(/while dictating\(&app\)/.test(up));
});

console.log(`\n${n} UI test groups passed`);
