# Halo

Hold a key, talk, let go, and polished text appears wherever you're typing. Halo is on-device dictation for Windows and Linux: speech recognition, speaker ID, cleanup and insertion all run on your PC. No accounts, no paid APIs.

Built with [Tauri 2](https://v2.tauri.app), [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) and [llama.cpp](https://github.com/ggml-org/llama.cpp).

## How it works

Hold **Right Alt** (configurable) anywhere. A pill springs up at the edge of your screen with a voice-reactive waveform, your live words and who's talking. Let go and your speech goes through five layers:

| # | Layer | What it does | Model |
|---|---|---|---|
| 1 | Speech → text | Transcribes, with live partial words while you talk | NVIDIA Parakeet TDT 0.6B v2 (int8, sherpa-onnx) |
| 2 | Who is talking | Matches your voice to enrolled speakers; unknown voices can be named later | 3D-Speaker ERes2Net (VoxCeleb) embeddings |
| 3 | Clean up | Removes fillers, stutters and false starts, fixes misheard words, keeps your meaning; casual / formal / verbatim per app and per speaker | Qwen 2.5 Instruct 0.5B / 1.5B / 3B (GGUF, llama.cpp) |
| 4 | Punctuation & grammar | Spacing, capitals, "i" → "I", doubled words, end punctuation | built in |
| 5 | Smart insert | Reads the focused control with UI Automation: search boxes and address bars get no punctuation; Google Docs and rich editors get a clipboard paste (your clipboard is restored); normal fields get typed | Windows UI Automation + SendInput |

Voice commands, applied before cleanup: **new line**, **new paragraph**, **scratch that** / **delete that**, **all caps _word_**, plus your own phrases. Custom words, replacements and snippets live in the Dictionary. Each layer can be switched off and its latency is shown on the Models page.

Speakers adapt as you use Halo: each confident match nudges the profile's voice centroid, and corrections you make in History are learned per speaker and fed back as vocabulary fixes and as context for the cleanup model.

A quick tap of the key (instead of a hold) goes hands-free until you press again. **Esc** cancels. Click the pill to start or stop. Drag it anywhere: it snaps to the nearest screen edge, wide on the top and bottom, tall on the sides.

## Install

Download `Halo_<version>_x64-setup.exe` from [Releases](../../releases). It isn't code-signed yet, so on the SmartScreen prompt click **More info → Run anyway**. On first run Halo walks you through your mic, your key, a one-minute voice enrollment and the model download (about 1.6 GB with the default cleanup model; stored in `%APPDATA%\app.halo.dictation\models`).

### Linux (Manjaro, Arch, Fedora, Ubuntu 22.04+; KDE or GNOME; Wayland or X11)

Download `Halo_<version>_amd64.AppImage` from [Releases](../../releases). No terminal, no installs:

1. In your file manager, right-click the file > **Properties** > **Permissions** > tick **Allow executing file as program** (Dolphin: "Is executable").
2. Double-click it. Halo adds itself to your app menu.
3. On **Wayland** your desktop shows two dialogs, once: confirm Halo's dictation shortcut (suggested **Ctrl+Alt+Space**; pick any key there), and allow Halo to control the keyboard (that is how it presses Ctrl+V for you). Tick "remember" if offered. On **X11** there are no dialogs and the key is **Right Alt**.

| | X11 | Wayland |
|---|---|---|
| Dictation key | Right Alt (any key, captured in Settings); Esc cancels | your desktop's GlobalShortcuts portal; hold to talk, or tap to start/stop if your desktop doesn't report releases |
| Inserting text | typed with XTest (any character), Ctrl+V for long text and Docs | clipboard + Ctrl+V through the RemoteDesktop portal, then your clipboard is restored; without permission: "Copied, press Ctrl+V" |
| Focused field | AT-SPI + active window | AT-SPI |
| Pill | always-on-top window | X11 (XFCE, Cinnamon, MATE...): a small window cut to the pill's shape that moves with it (solid when no compositor runs); KDE / wlroots: layer-shell overlay; GNOME: the X11 pill through XWayland |

Data lives in `~/.local/share/app.halo.dictation`. "Start when you log in" writes `~/.config/autostart/Halo.desktop`; the tray uses StatusNotifierItem (GNOME needs the AppIndicator extension, which Manjaro GNOME ships). If the pill flickers or leaves marks, Settings > Linux > **Compatibility pill** draws it fully solid (on Wayland it also shows it through XWayland).

## Develop

Requirements: Rust (stable), Node.js 20+, CMake, Visual Studio 2022 Build Tools and LLVM (`winget install LLVM.LLVM`) for bindgen.

```bash
npm install
npm run dev        # run the app
npm run build      # NSIS + MSI installers in src-tauri/target/release/bundle
npm test           # halo-core unit tests + UI logic tests
npm run screens    # screenshots of the real UI against the mocked backend (needs Python + Playwright)
```

The C runtime is linked statically (`.cargo/config.toml`, `CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded` in CI) to match sherpa-onnx's prebuilt `/MT` libraries.

The UI in `ui/` is plain HTML/CSS/JS modules. Opened in a normal browser it runs against `ui/js/mock.js`, so you can design without the backend (`ui/overlay.html?demo=speaking&edge=left` previews the pill).

### Layout

```
crates/halo-core   pure Rust: voice commands, fillers, dictionary, vocabulary bias, grammar pass,
                   search-box text, field classification, speaker math, stats (unit-tested)
crates/halo-win    Windows: low-level keyboard hook, UI Automation focus info, SendInput typing,
                   clipboard save/paste/restore
crates/halo-linux  Linux: X11 key grab / GlobalShortcuts portal, XTest / RemoteDesktop portal,
                   AT-SPI focus info, clipboard, layer-shell pill, launcher entry
src-tauri          the app: audio capture, models + downloads, STT, speaker ID, LLM cleanup,
                   pipeline, SQLite history, tray, overlay window
ui                 main window (index.html) and the pill (overlay.html)
```

Linux builds need `libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libasound2-dev libgtk-layer-shell-dev cmake clang` (Ubuntu names); `npx tauri build --bundles appimage`, then `scripts/linux-repack.sh <version> dist`.

CI (`.github/workflows/build.yml`) runs the tests (including the X11 layer against a real X server), builds the Windows installers and the Linux AppImage (on Ubuntu 22.04 for glibc compatibility), launches the AppImage headless on Ubuntu and on Arch Linux and screenshots it, drags the pill around under XFCE's window manager (compositor on and off) and checks no trails are left, and attaches everything to a release named after `package.json`'s version.
