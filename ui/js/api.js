// Bridge to the Rust backend. Inside Tauri it calls commands and listens to
// events; in a plain browser (design preview, screenshots, UI tests) it falls
// back to a mocked backend with realistic data.

const T = window.__TAURI__;
export const isTauri = !!(T && T.core && T.core.invoke);

let mockMod = null;
async function mock() {
  if (!mockMod) mockMod = await import('./mock.js');
  return mockMod;
}

export async function call(cmd, args = {}) {
  if (isTauri) return T.core.invoke(cmd, args);
  return (await mock()).invoke(cmd, args);
}

export async function on(evt, cb) {
  if (isTauri) return T.event.listen(evt, (e) => cb(e.payload));
  return (await mock()).listen(evt, cb);
}
