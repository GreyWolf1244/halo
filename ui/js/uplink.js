// Uplink: Halo's in-app updates (same name and wording as Daniel's Android
// apps: "Check uplink", "Incoming transmission", "Received"). The backend
// (src-tauri/src/uplink.rs) checks, downloads, verifies and installs; this
// file turns its status into words and draws the small notice. Built from the
// existing toast, button and meter parts; nothing new to look at.
import { esc } from './ui.js';

// Antenna / satellite dish glyph, drawn like the other line icons.
export const DISH = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 9.5a8 8 0 0 0 10 10z"/><path d="M9.5 14.5l4-4"/><circle cx="14.5" cy="9.5" r="1.2"/><path d="M16.5 5.5a4 4 0 0 1 2 2M17.5 2.8a7 7 0 0 1 3.7 3.7"/><path d="M8 20.5h5"/></svg>';

/** Words and controls for one status (pure: unit-tested in scripts/test-ui.mjs). */
export function uplinkView(s) {
  if (!s) return { line: '', dot: 'off', action: 'check', busy: false };
  const v = s.incoming?.version;
  const pct = s.progress != null ? Math.round(s.progress * 100) : null;
  switch (s.phase) {
    case 'checking': return { line: 'Checking uplink…', dot: '', action: null, busy: true };
    case 'current': return { line: 'Up to date. No transmissions.', dot: '', action: 'check', busy: false };
    case 'incoming': return { line: s.error ? s.error : `Incoming transmission · Halo ${v}`, dot: s.error ? 'bad' : 'warn', action: 'install', busy: false };
    case 'receiving': return { line: pct != null ? `Receiving… ${pct}%` : 'Receiving…', dot: '', action: null, busy: true, pct };
    case 'waiting': return { line: 'Received. Installs when you finish dictating.', dot: '', action: null, busy: true };
    case 'received': return { line: 'Received. Restarting Halo…', dot: '', action: null, busy: true };
    case 'error': return { line: s.error || 'Couldn’t reach the uplink.', dot: 'bad', action: 'check', busy: false };
    default: return { line: s.last_checked ? 'Up to date. No transmissions.' : 'Not checked yet.', dot: 'off', action: 'check', busy: false };
  }
}

/** Show the small notice? Only for a new version the user hasn't put off. */
export function noticeFor(s, dismissed) {
  if (!s || !s.supported || !s.incoming) return false;
  if (s.phase === 'incoming') return s.incoming.version !== s.skipped && s.incoming.version !== dismissed;
  // Keep it up while an install started from it runs.
  return ['receiving', 'waiting', 'received'].includes(s.phase);
}

let dismissed = null;
let note = null;
let cur = null;

/** The bottom-right notice in the main window (existing toast look). */
export function renderNotice(s, call) {
  cur = s;
  const want = noticeFor(s, dismissed);
  if (!want) { if (note) { const n = note; note = null; n.classList.add('out'); setTimeout(() => n.remove(), 220); } return; }
  let host = document.querySelector('.toasts');
  if (!host) { host = document.createElement('div'); host.className = 'toasts'; document.body.appendChild(host); }
  if (!note) {
    note = document.createElement('div');
    note.className = 'toast uplink-note';
    note.setAttribute('role', 'status');
    host.appendChild(note);
    note.addEventListener('click', async (e) => {
      const b = e.target.closest('[data-up]');
      if (!b) return;
      if (b.dataset.up === 'later') {
        dismissed = cur?.incoming?.version || null;
        try { await call('uplink_later', { version: dismissed }); } catch {}
        renderNotice(null, call);
      }
      if (b.dataset.up === 'install') { b.disabled = true; call('uplink_install').catch(() => {}); }
    });
  }
  const v = uplinkView(s);
  const idle = s.phase === 'incoming';
  note.innerHTML = `<span class="up-ic">${DISH}</span><div class="up-t"><div>${idle ? 'Incoming transmission' : esc(v.line)}</div><div class="k">${idle ? `Halo ${esc(s.incoming.version)}${s.error ? ' · ' + esc(s.error) : ''}` : `Halo ${esc(s.incoming.version)}`}</div></div>${idle ? '<button class="btn sm" data-up="install">Install</button><button class="btn ghost sm" data-up="later">Later</button>' : ''}`;
}
