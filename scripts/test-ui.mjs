// UI logic tests (no browser needed): word diff, stats math (JS twin of
// halo-core), pill edge geometry, spring easing generation.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { diffWords, diffSummary, computeStats, nearestEdge, pillRect, edgePos, fmtMinutes, fmtMs, weekday, wordCount } from '../ui/js/logic.js';
import { springCurve } from '../ui/js/motion.js';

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

console.log(`\n${n} UI test groups passed`);
