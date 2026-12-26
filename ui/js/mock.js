// Mocked backend for running the UI in a plain browser (design preview,
// headless screenshots, UI tests). Deterministic data shaped exactly like the
// Rust commands' results.
import { computeStats, localDay, DAY, wordCount, diffWords, diffSummary } from './logic.js';

const listeners = new Map();
export function listen(evt, cb) {
  if (!listeners.has(evt)) listeners.set(evt, new Set());
  listeners.get(evt).add(cb);
  return () => listeners.get(evt).delete(cb);
}
export function emit(evt, payload) {
  (listeners.get(evt) || []).forEach((cb) => cb(payload));
}
window.__haloMock = { emit, listeners };

function rng(seed) {
  return () => { seed |= 0; seed = (seed + 0x6d2b79f5) | 0; let t = Math.imul(seed ^ (seed >>> 15), 1 | seed); t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; return ((t ^ (t >>> 14)) >>> 0) / 4294967296; };
}
const R = rng(42);
const norm2 = (s) => s.split(/\s+/).map((w) => w.toLowerCase().replace(/[^\p{L}\p{N}]/gu, '')).filter(Boolean).join(' ');
const pick = (a) => a[Math.floor(R() * a.length)];

const APPS = [
  { app: 'Google Docs', app_key: 'google-docs', host: 'Chrome', kind: 'rich', method: 'pasted', style: 'formal', w: 30 },
  { app: 'Discord', app_key: 'discord', host: null, kind: 'rich', method: 'pasted', style: 'casual', w: 22 },
  { app: 'Chrome', app_key: 'chrome', host: null, kind: 'address_bar', method: 'typed', style: 'casual', w: 16 },
  { app: 'Notepad', app_key: 'notepad', host: null, kind: 'text', method: 'typed', style: 'casual', w: 11 },
  { app: 'Google Sheets', app_key: 'google-sheets', host: 'Chrome', kind: 'rich', method: 'pasted', style: 'casual', w: 7 },
  { app: 'Gmail', app_key: 'gmail', host: 'Chrome', kind: 'rich', method: 'pasted', style: 'formal', w: 6 },
  { app: 'VS Code', app_key: 'code', host: null, kind: 'rich', method: 'pasted', style: 'casual', w: 5 },
];
const TEXTS = {
  'google-docs': [
    ['so um our autonomous routine like starts by turning 90 degrees toward the goal then drives forward twenty four inches and scores the preload', 'Our autonomous routine starts by turning ninety degrees toward the goal, then drives forward 24 inches and scores the preload.'],
    ['the drivetrain uses six motors uh with a two to one gear ratio for speed', 'The drivetrain uses six motors with a 2:1 gear ratio for speed.'],
    ['for the engineering notebook we tested three intake designs and the the roller intake was the most consistent', 'For the engineering notebook, we tested three intake designs, and the roller intake was the most consistent.'],
    ['um next week we want to tune the PID loop so the robot stops within half an inch', 'Next week we want to tune the PID loop so the robot stops within half an inch.'],
  ],
  discord: [
    ['yeah I I can be there at 3, uh, bring the new intake', 'yeah I can be there at 3, bring the new intake'],
    ['um did anyone push the auton code yet', 'did anyone push the auton code yet?'],
    ['lol the claw stalled again we need a ratchet', 'lol the claw stalled again we need a ratchet'],
    ['ok so like practice is at four on thursday', 'ok practice is at four on thursday'],
  ],
  chrome: [
    ['VEX Over Under skills autonomous route.', 'vex over under skills autonomous route'],
    ['How to tune a PID loop for a drivetrain?', 'how to tune a PID loop for a drivetrain'],
    ['Weather in East Grand Forks.', 'weather in east grand forks'],
    ['Guitar chords for Wonderwall.', 'guitar chords for wonderwall'],
  ],
  notepad: [
    ['ideas for the next build um lower the arm pivot and add a second ratchet', 'Ideas for the next build: lower the arm pivot and add a second ratchet'],
    ['shopping list new line zip ties new line rubber bands new line shaft collars', 'Shopping list\nZip ties\nRubber bands\nShaft collars'],
  ],
  'google-sheets': [['motor temps left 41 right 39 intake 44', 'Motor temps: left 41, right 39, intake 44.']],
  gmail: [["hi coach uh the intake is fixed I'll bring it on Tuesday thanks Daniel", "Hi coach, the intake is fixed. I'll bring it on Tuesday. Thanks, Daniel"]],
  code: [['add a comment that says this function converts encoder ticks to inches', '// Converts encoder ticks to inches']],
};
const FILL = ['um', 'uh', 'like', 'um', 'you know'];

function genHistory() {
  const now = Date.now();
  const today = localDay(now);
  const rows = [];
  let id = 1;
  const weights = APPS.flatMap((a) => Array(a.w).fill(a));
  for (let back = 139; back >= 0; back--) {
    const day = today - back;
    const active = back <= 11 || R() > 0.3;
    if (!active) continue;
    const n = back === 0 ? 31 : Math.floor(6 + R() * 26 + (back < 30 ? 6 : 0));
    for (let k = 0; k < n; k++) {
      const a = pick(weights);
      const [raw, clean] = pick(TEXTS[a.app_key]);
      const hourW = [8, 9, 9, 10, 10, 13, 14, 14, 15, 16, 19, 20, 21];
      let hour = pick(hourW);
      let ts = (day * DAY) + new Date().getTimezoneOffset() * 60000 + hour * 3600000 + Math.floor(R() * 3500000);
      if (back === 0) { ts = now - (n - k) * 9 * 60000; hour = new Date(ts).getHours(); }
      const words = wordCount(clean);
      const dur = Math.round((words / (128 + R() * 30)) * 60000) + 600;
      const sum = diffSummary(diffWords(raw, clean));
      const fillers = raw.split(/\s+/).map((w) => w.toLowerCase().replace(/[^a-z]/g, '')).filter((w) => ['um', 'uh', 'like'].includes(w) && !clean.toLowerCase().split(/\W+/).includes(w));
      rows.push({
        id: id++, ts, app: a.app, app_key: a.app_key, host: a.host, exe: '', title: '', kind: a.kind, method: a.method,
        speaker_id: back === 1 && k === 3 ? null : 1, speaker: back === 1 && k === 3 ? '' : 'Daniel', speaker_conf: 90 + Math.floor(R() * 9),
        raw, cleaned: clean, final_text: clean, words, duration_ms: dur,
        latency: { stt: 160 + Math.floor(R() * 60), speaker: 14 + Math.floor(R() * 6), clean: a.kind === 'address_bar' ? 120 : 360 + Math.floor(R() * 160), check: 2 + Math.floor(R() * 3), insert: a.method === 'pasted' ? 470 : 30 + Math.floor(R() * 30), total: 0 },
        fillers, change_rate: Math.min(1, diffWords(norm2(raw), norm2(clean)).filter((o) => o.op === 'del').length / Math.max(1, wordCount(raw))), edited_text: null, edited_words: null,
        audio: back === 0 && k > 26, style: a.style, commands: raw.includes('new line') ? ['new line'] : [],
      });
      const L = rows[rows.length - 1].latency; L.total = L.stt + L.speaker + L.clean + L.check + L.insert;
    }
  }
  return rows.sort((a, b) => a.ts - b.ts);
}

const db = {
  history: genHistory(),
  settings: {
    hotkey_vk: 0xa5, hotkey_mods: 0, mode: 'hold', mic: null, typing_wpm: 40, default_style: 'casual',
    app_styles: { 'google-docs': 'formal', winword: 'formal', 'word-web': 'formal', outlook: 'formal', gmail: 'formal', discord: 'casual', slack: 'casual', whatsapp: 'casual' },
    search_mode: 'strip', pill_edge: 'bottom', pill_pos: 0.5, pill_idle: true, pill_locked: false, theme: 'dark', accent: 'aurora', reduce_motion: false,
    history_days: 0, keep_audio: false, audio_days: 7, autostart: true, restore_clipboard: true,
    layers: { speaker: true, cleanup: true, grammar: true, smart_insert: true }, llm_size: '1.5b', speed: 'auto', auto_speaker: true, focus_voice: 'auto', focus_level: 'normal', focus_dropped_secs: 12, onboarded: true, user_name: 'Daniel', paused: false, hotkey_label: 'Right Alt',
  },
  speakers: [
    { id: 1, name: 'Daniel', color: '#ffcf6b', is_me: true, samples: 312, learned_min: 42, level: 4, progress: 0.4, to_next_min: 18, style: 'auto', corrections: 9, vocab: ['VEXcode', 'PID', 'odometry', 'Ridge', 'drivetrain', 'ratchet'], words: 48213, dictations: 1106, last_used: Date.now() },
  ],
  unknown: [{ id: 1, count: 3, first_ts: Date.now() - DAY - 3600e3, last_ts: Date.now() - DAY + 2 * 3600e3, last_dictation: 5 }],
  dict: [
    ...['VEXcode', 'PID', 'odometry', 'Ridge', 'drivetrain', 'ratchet', 'Parakeet', 'East Grand Forks', 'Over Under'].map((k, i) => ({ id: i + 1, kind: 'word', key: k, value: '', speaker_id: i < 6 ? 1 : null, enabled: true, uses: 40 - i * 3 })),
    { id: 20, kind: 'replace', key: 'vex code', value: 'VEXcode', speaker_id: null, enabled: true, uses: 12 },
    { id: 21, kind: 'replace', key: 'auton', value: 'autonomous', speaker_id: null, enabled: false, uses: 0 },
    { id: 30, kind: 'snippet', key: 'my address', value: '301 7th Street NW, East Grand Forks, MN 56721', speaker_id: null, enabled: true, uses: 4 },
    { id: 31, kind: 'snippet', key: 'team sign off', value: 'Thanks,\\nDaniel (Ridge Robotics)', speaker_id: null, enabled: true, uses: 7 },
    { id: 40, kind: 'command', key: 'insert divider', value: '\\n———\\n', speaker_id: null, enabled: true, uses: 2 },
  ],
  models: {
    stt: { ready: true, loaded: true }, speaker: { ready: true, loaded: true }, 'llm-0.5b': { ready: false }, 'llm-1.5b': { ready: true, loaded: true }, 'llm-3b': { ready: false, partial: 0 },
  },
};
db.history.forEach((d) => (d.latency.total = d.latency.total || 700));

const SPECS = [
  ['stt', 'Parakeet TDT 0.6B v2', 482440461], ['speaker', '3D-Speaker ERes2Net (VoxCeleb)', 26485264],
  ['llm-0.5b', 'Qwen 2.5 0.5B Instruct', 491400032], ['llm-1.5b', 'Qwen 2.5 1.5B Instruct', 1117320736], ['llm-3b', 'Qwen 2.5 3B Instruct', 2104932768],
];

function rows() {
  return db.history.map((d) => { const dt = new Date(d.ts); return { day: localDay(d.ts), hour: dt.getHours(), app: d.app, speaker: d.speaker, words: d.words, duration_ms: d.duration_ms, total_ms: d.latency.total, fillers: d.fillers, final_text: d.final_text, change_rate: d.change_rate, edited_words: d.edited_words }; });
}
const lastLatency = () => db.history[db.history.length - 1].latency;

function modelsStatus() {
  return {
    models: SPECS.map(([id, name, size]) => ({ id, name, size, ready: !!db.models[id].ready, partial: db.models[id].partial || 0, disk: db.models[id].ready ? size : 0, loaded: !!db.models[id].loaded, downloading: !!db.models[id].downloading, queued: false })),
    llm_size: db.settings.llm_size, speed: db.settings.speed, speed_effective: db.settings.speed === 'auto' || !db.settings.speed ? 'balanced' : db.settings.speed, tier: 'mid', layers: db.settings.layers, latency: lastLatency(), compute: 'CPU', threads: 8, models_dir: 'C:\\Users\\Daniel\\AppData\\Roaming\\app.halo.dictation\\models',
  };
}

let downloadTimer = null;
function simulateDownload(ids) {
  for (const id of ids) db.models[id].downloading = true;
  clearInterval(downloadTimer);
  downloadTimer = setInterval(() => {
    const id = ids.find((x) => !db.models[x].ready);
    if (!id) { clearInterval(downloadTimer); emit('halo://models-changed'); return; }
    const spec = SPECS.find((s) => s[0] === id);
    const m = db.models[id];
    // The speech model is a .tar.bz2: after the download it unpacks, with progress (v0.2.1).
    if (id === 'stt' && m.partial >= spec[2] && (m.unpacked || 0) < spec[2]) {
      m.unpacked = Math.min(spec[2], (m.unpacked || 0) + spec[2] / 6);
      emit('halo://model-progress', { id, phase: 'extract', done: m.unpacked, total: spec[2], rate: 0, message: null });
      return;
    }
    m.partial = Math.min(spec[2], (m.partial || 0) + spec[2] / 24);
    emit('halo://model-progress', { id, phase: m.partial >= spec[2] && (id !== 'stt' || m.unpacked >= spec[2]) ? 'done' : 'download', done: m.partial, total: spec[2], rate: 38e6, message: null });
    if (m.partial >= spec[2] && (id !== 'stt' || m.unpacked >= spec[2])) { m.ready = true; m.downloading = false; m.loaded = true; }
  }, 250);
}

let meterTimer = null;
function simulateMeter(on) {
  clearInterval(meterTimer);
  if (!on) return;
  let t = 0;
  meterTimer = setInterval(() => { t += 0.033; emit('halo://level', Math.max(0, 0.45 + 0.35 * Math.sin(t * 7) * Math.sin(t * 2.3) + (R() - 0.5) * 0.2)); }, 33);
}

let uplinkState = null;
function uplinkMock() {
  if (!uplinkState) {
    const inc = typeof location !== 'undefined' && /uplink/.test(location.search);
    uplinkState = { current: '0.1.8', phase: inc ? 'incoming' : 'current', incoming: inc ? { version: '0.1.9', notes: 'Faster cleanup on older laptops.\nFixes the pill on second monitors.', date: null } : null, progress: null, error: null, last_checked: Date.now(), supported: true };
  }
  return uplinkState;
}

const HANDLERS = {
  app_info: () => ({ version: '0.1.0', platform: 'windows', hotkey: 'Right Alt', hook_error: null, data_dir: 'C:\\Users\\Daniel\\AppData\\Roaming\\app.halo.dictation', models_dir: 'C:\\Users\\Daniel\\AppData\\Roaming\\app.halo.dictation\\models', compute: 'CPU', threads: 8 }),
  settings_get: () => ({ ...db.settings }),
  settings_set: ({ patch }) => { Object.assign(db.settings, patch); emit('halo://settings', { ...db.settings }); return { ...db.settings }; },
  // Like the real backend: recording ends with the first key (here F8 after
  // 1.4 s, as if pressed in another app) unless the page records one first.
  hotkey_capture: ({ on }) => {
    clearTimeout(db.capT); db.capturing = !!on;
    if (on) db.capT = setTimeout(() => { if (!db.capturing) return; db.capturing = false; db.settings.hotkey_label = 'F8'; emit('halo://hotkey', { vk: 0x77, mods: 0, label: 'F8' }); }, 1400);
  },
  hotkey_record: ({ vk, mods }) => {
    if (!db.capturing || !vk) return false;
    db.capturing = false; clearTimeout(db.capT);
    const names = { 0xa4: 'Left Alt', 0xa5: 'Right Alt', 0xa2: 'Left Ctrl', 0xa3: 'Right Ctrl', 0x14: 'Caps Lock' };
    const name = names[vk] || (vk >= 0x70 && vk <= 0x87 ? `F${vk - 0x6f}` : String.fromCharCode(vk));
    const label = [mods & 1 ? 'Ctrl' : '', mods & 4 ? 'Alt' : '', mods & 2 ? 'Shift' : '', mods & 8 ? 'Win' : '', name].filter(Boolean).join(' + ');
    db.settings.hotkey_label = label; emit('halo://hotkey', { vk, mods, label });
    return true;
  },
  pause_toggle: () => (db.settings.paused = !db.settings.paused),
  dictate_toggle: () => {},
  // Uplink. `?uplink` in the page URL starts with an incoming transmission (design preview).
  uplink_status: () => ({ ...uplinkMock(), auto: db.settings.uplink_auto !== false, skipped: db.settings.uplink_skip || '' }),
  uplink_check: async () => { const u = uplinkMock(); u.phase = 'checking'; emit('halo://uplink', { ...u }); await new Promise((r) => setTimeout(r, 700)); u.phase = 'incoming'; u.incoming = { version: '0.1.9', notes: 'Faster cleanup on older laptops.\nFixes the pill on second monitors.', date: null }; u.last_checked = Date.now(); emit('halo://uplink', { ...u, auto: true, skipped: '' }); return { ...u, auto: true, skipped: '' }; },
  uplink_install: async () => { const u = uplinkMock(); for (let p = 0; p <= 1; p += 0.2) { u.phase = 'receiving'; u.progress = p; emit('halo://uplink', { ...u, auto: true, skipped: '' }); await new Promise((r) => setTimeout(r, 300)); } u.phase = 'received'; u.progress = null; emit('halo://uplink', { ...u, auto: true, skipped: '' }); },
  uplink_later: ({ version }) => { db.settings.uplink_skip = version; },
  home_data: () => {
    const today = localDay(Date.now());
    return { user_name: db.settings.user_name, today, stats: computeStats(rows(), today, 30, db.settings.typing_wpm), recent: db.history.slice(-5).reverse(), hotkey: db.settings.hotkey_label, mode: db.settings.mode, paused: db.settings.paused, layers: { stt: true, speaker: true, llm: true, layers: db.settings.layers, compute: 'CPU' }, latency: lastLatency() };
  },
  stats: ({ range }) => computeStats(rows(), localDay(Date.now()), { week: 7, '30d': 30, year: 365 }[range] ?? (range === 'all' ? null : 30), db.settings.typing_wpm),
  history_list: ({ query = {} }) => {
    let r = db.history.slice().reverse();
    if (query.q) { const q = query.q.toLowerCase(); r = r.filter((d) => (d.final_text + d.raw + d.app).toLowerCase().includes(q)); }
    if (query.app) r = r.filter((d) => d.app === query.app);
    if (query.kind === 'search') r = r.filter((d) => d.kind === 'search' || d.kind === 'address_bar');
    if (query.since) r = r.filter((d) => d.ts >= query.since);
    const off = query.offset || 0;
    return r.slice(off, off + (query.limit || 50));
  },
  history_apps: () => { const m = new Map(); db.history.forEach((d) => m.set(d.app, (m.get(d.app) || 0) + 1)); return [...m.entries()].sort((a, b) => b[1] - a[1]); },
  history_get: ({ id }) => db.history.find((d) => d.id === id),
  history_delete: ({ id }) => { db.history = db.history.filter((d) => d.id !== id); },
  history_clear: () => { db.history = []; },
  history_reinsert: () => {},
  history_reclean: async ({ id, style }) => { await new Promise((r) => setTimeout(r, 700)); const d = db.history.find((x) => x.id === id); d.style = style; if (style === 'formal') d.final_text = d.final_text.replace(/^./, (c) => c.toUpperCase()).replace(/([^.?!])$/, '$1.'); if (style === 'verbatim') d.final_text = d.raw; return { ...d }; },
  history_edit: ({ id, content }) => { const d = db.history.find((x) => x.id === id); d.edited_text = content; d.edited_words = diffWords(d.final_text, content).filter((o) => o.op !== 'eq').length; return { ...d }; },
  history_audio: () => { throw 'No audio saved for this dictation'; },
  copy_text: () => {},
  speakers_list: () => ({ speakers: db.speakers, unknown: db.unknown, auto: db.settings.auto_speaker, focus: { on: db.settings.focus_voice === 'on' || (db.settings.focus_voice !== 'off' && db.speakers.length > 0), level: db.settings.focus_level, dropped_secs: db.settings.focus_dropped_secs, enrolled: db.speakers.length > 0 } }),
  speaker_rename: ({ id, name }) => { db.speakers.find((s) => s.id === id).name = name; },
  speaker_delete: ({ id }) => { db.speakers = db.speakers.filter((s) => s.id !== id); },
  speaker_style: ({ id, style }) => { db.speakers.find((s) => s.id === id).style = style; },
  speaker_set_me: ({ id }) => db.speakers.forEach((s) => (s.is_me = s.id === id)),
  speaker_merge: ({ from }) => { db.speakers = db.speakers.filter((s) => s.id !== from); },
  unknown_name: ({ id, name }) => { db.unknown = db.unknown.filter((u) => u.id !== id); const nid = db.speakers.length + 1; db.speakers.push({ id: nid, name: name || 'New speaker', color: '#9b7bff', is_me: false, samples: 3, learned_min: 0.4, level: 1, progress: 0.13, to_next_min: 2.6, style: 'auto', corrections: 0, vocab: [], words: 41, dictations: 3, last_used: Date.now() }); return nid; },
  unknown_ignore: ({ id }) => { db.unknown = db.unknown.filter((u) => u.id !== id); },
  enroll_start: () => simulateMeter(true),
  enroll_stop: async () => { simulateMeter(false); await new Promise((r) => setTimeout(r, 400)); return { ok: true, seconds: 3.2, heard: '', count: 1 }; },
  enroll_finish: ({ name }) => { const id = db.speakers.length + 1; db.speakers.push({ id, name, color: '#5ff5dc', is_me: false, samples: 5, learned_min: 0.3, level: 1, progress: 0.1, to_next_min: 2.7, style: 'auto', corrections: 0, vocab: [], words: 0, dictations: 0, last_used: Date.now() }); return id; },
  enroll_cancel: () => simulateMeter(false),
  dict_list: () => db.dict.slice(),
  dict_save: ({ entry }) => { if (entry.id) { Object.assign(db.dict.find((e) => e.id === entry.id), entry); return entry.id; } const id = Math.max(...db.dict.map((e) => e.id)) + 1; db.dict.push({ ...entry, id, uses: 0 }); return id; },
  dict_delete: ({ id }) => { db.dict = db.dict.filter((e) => e.id !== id); },
  models_status: () => modelsStatus(),
  model_download: ({ ids }) => simulateDownload(ids),
  model_cancel: () => clearInterval(downloadTimer),
  model_delete: ({ id }) => { db.models[id] = { ready: false }; },
  mic_list: () => ({ devices: ['Microphone (Blue Yeti)', 'Headset Microphone (Arctis 7)', 'Microphone Array (Realtek)'], default: 'Microphone (Blue Yeti)' }),
  mic_test_start: () => simulateMeter(true),
  mic_test_stop: () => simulateMeter(false),
  overlay_info: () => ({ mode: 'canvas', alpha: true }), overlay_frame: () => {}, overlay_hitbox: () => {}, overlay_drag: () => {}, overlay_save_pos: ({ edge, pos }) => { db.settings.pill_edge = edge; db.settings.pill_pos = pos; },
  window_minimize: () => {}, window_toggle_maximize: () => {}, window_close: () => {}, app_quit: () => {},
};

export async function invoke(cmd, args) {
  const h = HANDLERS[cmd];
  if (!h) throw new Error(`mock: no handler for ${cmd}`);
  const v = await h(args || {});
  return v === undefined ? null : JSON.parse(JSON.stringify(v));
}

export const __db = db;
