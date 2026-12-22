// The dictation key while Halo's own window is in front (Windows).
//
// On Windows the low-level keyboard hook can miss keys while Halo's own
// window (WebView2) has the keyboard, so the dictation key would do nothing
// in onboarding's "Try pressing it now" and first-dictation steps or in any
// of Halo's own text boxes. This page therefore forwards the configured key
// itself: keydown/keyup in the capture phase, before any page handler, to the
// dictation_key command, which drives the same press/release path as the hook
// (the backend ignores a press both of them see twice).
//
// - The key is swallowed (preventDefault) on the way down and up, so Alt can't
//   open WebView2's / the window's menu and Space can't press a button.
// - Losing focus or being hidden mid-press counts as letting go, so a
//   dictation can never get stuck listening.
// - Esc cancels a dictation that is listening, as it does in other apps.
// - Nothing happens while a new key is being recorded (keyrec.js owns keys then).
//
// Pure logic (no Tauri, no DOM globals) so scripts/test-ui.mjs can drive it.

import { codeToVk, modsOf } from './keyrec.js';

/**
 * send(action): 'down' | 'up' | 'cancel'.
 * getKey(): { vk, mods, paused } of the configured dictation key.
 * isRecording(): a new key is being recorded.
 * isListening(): a dictation is listening (Esc cancels it).
 */
export function createDictKey({ send, getKey, isRecording = () => false, isListening = () => false }) {
  let pressed = false;
  const swallow = (e) => { e.preventDefault?.(); e.stopPropagation?.(); return true; };
  const release = () => { if (pressed) { pressed = false; send('up'); } };
  return {
    get pressed() { return pressed; },
    /** keydown / keyup-shaped event; returns true when it swallowed it. */
    onKey(e) {
      if (e.type !== 'keydown' && e.type !== 'keyup') return false;
      if (isRecording()) { pressed = false; return false; }
      const key = getKey() || {};
      const vk = codeToVk(e.code);
      const hot = !!key.vk && vk === key.vk && !key.paused;
      if (e.type === 'keydown') {
        if (hot) {
          const need = key.mods || 0;
          if (pressed) return swallow(e); // auto-repeat
          if ((modsOf(e, vk) & need) !== need) return false;
          pressed = true;
          send('down');
          return swallow(e);
        }
        if (e.code === 'Escape' && (pressed || isListening())) {
          send('cancel');
          return swallow(e);
        }
        return false;
      }
      // keyup
      if (hot) { release(); return swallow(e); }
      return false;
    },
    /** Focus left the page or it was hidden: the key can't be held any more. */
    onBlur() { release(); },
  };
}

/** Wire to a window/document; returns { detach, dk }. */
export function attachDictKey(win, doc, handlers) {
  const dk = createDictKey(handlers);
  const k = (e) => dk.onKey(e);
  const b = () => dk.onBlur();
  const v = () => { if (doc.visibilityState === 'hidden') dk.onBlur(); };
  win.addEventListener('keydown', k, true);
  win.addEventListener('keyup', k, true);
  win.addEventListener('blur', b);
  doc.addEventListener('visibilitychange', v);
  return { dk, detach() { win.removeEventListener('keydown', k, true); win.removeEventListener('keyup', k, true); win.removeEventListener('blur', b); doc.removeEventListener('visibilitychange', v); } };
}
