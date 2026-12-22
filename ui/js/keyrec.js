// Recording a new dictation key from Halo's own window ("Change" in Settings
// and in onboarding).
//
// The system-wide listener (Windows keyboard hook / X11 keyboard grab) records
// the key whichever window is in front and swallows it, so normally this page
// never sees it. This recorder is the fallback for when the page does see it
// (Halo's window focused and the key reached the page): it turns the keydown
// into the same Windows virtual-key code the backend uses and hands it over
// with hotkey_record. Every key is swallowed here too (preventDefault), so Alt
// can't reach WebView2's menu handling and Space/Enter can't press a button.
// Esc cancels.
//
// Pure logic (no Tauri, no DOM globals) so scripts/test-ui.mjs can drive it.

export const MOD_CTRL = 1, MOD_SHIFT = 2, MOD_ALT = 4, MOD_WIN = 8;

const NAMED = {
  Backspace: 0x08, Tab: 0x09, Enter: 0x0d, NumpadEnter: 0x0d, Pause: 0x13, CapsLock: 0x14, Escape: 0x1b, Space: 0x20,
  PageUp: 0x21, PageDown: 0x22, End: 0x23, Home: 0x24, ArrowLeft: 0x25, ArrowUp: 0x26, ArrowRight: 0x27, ArrowDown: 0x28,
  PrintScreen: 0x2c, Insert: 0x2d, Delete: 0x2e, MetaLeft: 0x5b, MetaRight: 0x5c, OSLeft: 0x5b, OSRight: 0x5c, ContextMenu: 0x5d,
  NumpadMultiply: 0x6a, NumpadAdd: 0x6b, NumpadSubtract: 0x6d, NumpadDecimal: 0x6e, NumpadDivide: 0x6f,
  NumLock: 0x90, ScrollLock: 0x91,
  ShiftLeft: 0xa0, ShiftRight: 0xa1, ControlLeft: 0xa2, ControlRight: 0xa3, AltLeft: 0xa4, AltRight: 0xa5,
  AudioVolumeMute: 0xad, MediaPlayPause: 0xb3,
  Semicolon: 0xba, Equal: 0xbb, Comma: 0xbc, Minus: 0xbd, Period: 0xbe, Slash: 0xbf, Backquote: 0xc0,
  BracketLeft: 0xdb, Backslash: 0xdc, BracketRight: 0xdd, Quote: 0xde,
};

/** KeyboardEvent.code -> Windows virtual-key code (0 = not a key Halo can use). */
export function codeToVk(code) {
  if (!code) return 0;
  if (NAMED[code]) return NAMED[code];
  let m;
  if ((m = /^Key([A-Z])$/.exec(code))) return m[1].charCodeAt(0);
  if ((m = /^Digit([0-9])$/.exec(code))) return 0x30 + +m[1];
  if ((m = /^Numpad([0-9])$/.exec(code))) return 0x60 + +m[1];
  if ((m = /^F([0-9]{1,2})$/.exec(code)) && +m[1] >= 1 && +m[1] <= 24) return 0x6f + +m[1];
  return 0;
}

const MODIFIER_VKS = new Set([0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0x5b, 0x5c]);
export const isModifierVk = (vk) => MODIFIER_VKS.has(vk);

/** Modifier bits held with this event, not counting the key itself. */
export function modsOf(e, vk) {
  let m = 0;
  if (e.ctrlKey && vk !== 0xa2 && vk !== 0xa3) m |= MOD_CTRL;
  if (e.shiftKey && vk !== 0xa0 && vk !== 0xa1) m |= MOD_SHIFT;
  if (e.altKey && vk !== 0xa4 && vk !== 0xa5) m |= MOD_ALT;
  if (e.metaKey && vk !== 0x5b && vk !== 0x5c) m |= MOD_WIN;
  return m;
}

/**
 * The recording state machine. `record(vk, mods)` is called once with the
 * key; `cancel()` once on Esc. After either, the recorder is done and ignores
 * everything. `stop()` ends it quietly (the backend recorded the key itself).
 * `onKey(e)` takes keydown/keyup-shaped events ({ type, code, repeat, ctrlKey,
 * shiftKey, altKey, metaKey, preventDefault?, stopPropagation? }) and returns
 * true when it swallowed the event.
 */
export function createKeyRecorder({ record, cancel }) {
  let active = true;
  let pending = 0; // modifier pressed alone so far (the latest one wins, like AltGr)
  const swallow = (e) => { e.preventDefault?.(); e.stopPropagation?.(); return true; };
  const finish = () => { active = false; pending = 0; };
  return {
    get active() { return active; },
    stop() { finish(); },
    onKey(e) {
      if (!active) return false;
      if (e.type !== 'keydown' && e.type !== 'keyup') return false;
      if (e.code === 'Escape' && e.type === 'keydown') { finish(); cancel(); return swallow(e); }
      const vk = codeToVk(e.code);
      if (e.type === 'keydown') {
        if (e.repeat || !vk) return swallow(e);
        if (isModifierVk(vk)) { pending = vk; return swallow(e); }
        const mods = modsOf(e, vk);
        finish(); record(vk, mods);
        return swallow(e);
      }
      // keyup: a modifier let go with nothing else pressed is the key on its own.
      if (pending && isModifierVk(vk)) { const k = pending; finish(); record(k, 0); }
      return swallow(e);
    },
  };
}

/**
 * Wire a recorder to a window (capture phase, before any page handler).
 * Returns the recorder; call .stop() and the returned detach() when done.
 */
export function attachKeyRecorder(win, handlers) {
  const rec = createKeyRecorder(handlers);
  let timer = 0;
  const h = (e) => {
    if (rec.active) { rec.onKey(e); if (!rec.active) timer = setTimeout(detach, 600); return; }
    // Just recorded: swallow the key-ups that follow (the key, a held Alt).
    if (e.type === 'keyup') { e.preventDefault(); e.stopPropagation(); }
  };
  const detach = () => { win.removeEventListener('keydown', h, true); win.removeEventListener('keyup', h, true); };
  win.addEventListener('keydown', h, true);
  win.addEventListener('keyup', h, true);
  rec.detach = () => { clearTimeout(timer); rec.stop(); detach(); };
  return rec;
}

// ---------------------------------------------------------------- page glue
// One recording at a time, shared by Settings and onboarding.
let current = null;

/** Start recording: the keycap shows "Press a key…", the backend listens
 *  system-wide and this page listens too. Ends on the next halo://hotkey
 *  (call stopRecording from that handler) or on Esc. */
export function startRecording(call, keyEl, win = window) {
  stopRecording();
  const prev = keyEl.textContent;
  keyEl.textContent = 'Press a key…';
  keyEl.classList.add('capturing');
  const rec = attachKeyRecorder(win, {
    record: (vk, mods) => { call('hotkey_record', { vk, mods }).catch(() => {}); },
    cancel: () => {
      call('hotkey_capture', { on: false }).catch(() => {});
      if (keyEl.isConnected) { keyEl.textContent = prev; keyEl.classList.remove('capturing'); }
      if (current === rec) current = null;
    },
  });
  current = rec;
  return call('hotkey_capture', { on: true });
}

/** Stop the page's side (the key was recorded or cancelled by the backend).
 *  Pass `call` to also stop the backend (leaving the page mid-recording). */
export function stopRecording(call = null) {
  if (!current) return;
  current.detach();
  current = null;
  if (call) call('hotkey_capture', { on: false }).catch(() => {});
}
export const isRecording = () => !!current?.active;
