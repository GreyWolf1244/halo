# Uplink: Halo's in-app updates

Same name and wording as Daniel's Android apps ("Check uplink", "Incoming transmission", "Received"). From v0.1.8.

## How it works
- `tauri-plugin-updater` (src-tauri/src/uplink.rs). Checks ~25 s after launch and every 4 h while Settings > Updates > *Check automatically* is on; a check never installs.
- The notice ("Incoming transmission · Halo x.y.z", Install / Later) and the Settings card are ui/js/uplink.js + ui/js/pages/settings.js. *Later* hides the notice for that version only.
- Install: download with progress, minisign check against `plugins.updater.pubkey` in src-tauri/tauri.conf.json, wait for any dictation to finish, then
  - Windows: NSIS installer in passive mode (small progress window, no questions), Halo starts again. MSI installs get the MSI. Installers aren't code-signed, so SmartScreen may show once.
  - Linux: the AppImage file is replaced in place (same path, same name) and Halo restarts. No terminal, no sudo. Halo must be running from its AppImage.

## Manifest
- Fixed URL the app reads: **https://github.com/GreyWolf1244/halo/releases/download/uplink/latest.json** (asset on the `uplink` prerelease; GitHub's `/releases/latest/` skips prereleases, so a fixed tag is used). Each version release also carries its own latest.json.
- Built by `scripts/uplink-manifest.mjs build` in the `uplink` job of build.yml from the run's signed installers; every signature is checked against the app's public key and the files. Notes come from `uplink-notes.md` (update it each release).
- Keys: `windows-x86_64-nsis`, `windows-x86_64` (setup.exe), `windows-x86_64-msi`, `linux-x86_64-appimage`, `linux-x86_64` (AppImage).

## Signing key
- Secrets: `TAURI_SIGNING_PRIVATE_KEY` (the key file's contents) and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Without them CI builds unsigned and skips the manifest.
- The key is kept outside the repo; never commit it. Losing it means installed copies can't update in-app any more (they'd need one manual install of a build with a new key).
- Manual fallback (no secrets): download the three installers, `npx tauri signer sign FILE` each, `node scripts/uplink-manifest.mjs build --version X --dir DIR`, upload the .sig files + latest.json to the version release and latest.json to the `uplink` release.

## Release checklist
Bump the version (package.json, src-tauri/Cargo.toml, src-tauri/tauri.conf.json), update uplink-notes.md, tag `vX.Y.Z`. The tag run publishes the release, then the `uplink` job publishes the manifest and range-checks every download.
