#!/usr/bin/env node
// Uplink manifest (latest.json) for Halo's in-app updates, plus a minisign
// signature checker so a bad .sig never reaches the manifest. No npm deps.
//
//   node scripts/uplink-manifest.mjs build --version 0.1.8 --dir <dir with installers + .sig> \
//        [--repo GreyWolf1244/halo] [--notes uplink-notes.md] [--out latest.json]
//     Finds Halo_<v>_x64-setup.exe, Halo_<v>_x64_en-US.msi, Halo_<v>_amd64.AppImage and their
//     .sig files, checks every signature against the public key in src-tauri/tauri.conf.json
//     (against the file itself when it's there), and writes the manifest with download URLs
//     on the v<version> release.
//   node scripts/uplink-manifest.mjs verify --manifest latest.json [--dir <dir>]
//     Checks a manifest's shape, version, URLs and signatures (and the files when given).
//   node scripts/uplink-manifest.mjs self-test
//     CI check: updater config, and build/verify round trip with a throwaway key.
//
// Manifest URL (fixed, updated on every release): the `uplink` release's latest.json,
//   https://github.com/<repo>/releases/download/uplink/latest.json  (see UPLINK.md)
import { createHash, createPublicKey, verify as edVerify, generateKeyPairSync, sign as edSign } from 'node:crypto';
import { readFileSync, writeFileSync, existsSync, mkdtempSync, readdirSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const args = Object.fromEntries(process.argv.slice(3).reduce((a, x, i, arr) => (x.startsWith('--') ? [...a, [x.slice(2), arr[i + 1]]] : a), []));

// ------------------------------------------------------------------ minisign
const b64 = (s) => Buffer.from(s, 'base64');
/** Tauri keys/sigs are base64 of the minisign text file. */
function parsePub(pubB64) {
  const lines = b64(pubB64).toString('utf8').trim().split('\n');
  const raw = b64(lines[lines.length - 1].trim());
  if (raw.length !== 42 || raw.subarray(0, 2).toString() !== 'Ed') throw new Error('not a minisign public key');
  return { keyId: raw.subarray(2, 10), pk: raw.subarray(10) };
}
function parseSig(sigB64) {
  const lines = b64(sigB64).toString('utf8').trim().split('\n');
  if (lines.length < 4 || !lines[2].startsWith('trusted comment: ')) throw new Error('not a minisign signature');
  const raw = b64(lines[1].trim());
  const alg = raw.subarray(0, 2).toString();
  if (raw.length !== 74 || (alg !== 'ED' && alg !== 'Ed')) throw new Error('bad signature block');
  return { alg, keyId: raw.subarray(2, 10), sig: raw.subarray(10), trusted: lines[2].slice(17), global: b64(lines[3].trim()) };
}
const edKey = (pk) => createPublicKey({ key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), pk]), format: 'der', type: 'spki' });
/** Check a signature: key id, the trusted comment, and (with data) the file itself. */
export function checkSig(pubB64, sigB64, data) {
  const pub = parsePub(pubB64), s = parseSig(sigB64), key = edKey(pub.pk);
  if (!s.keyId.equals(pub.keyId)) throw new Error(`signed with key ${s.keyId.toString('hex')}, app trusts ${pub.keyId.toString('hex')}`);
  if (!edVerify(null, Buffer.concat([s.sig, Buffer.from(s.trusted)]), key, s.global)) throw new Error('trusted comment signature invalid');
  if (data) {
    const msg = s.alg === 'ED' ? createHash('blake2b512').update(data).digest() : data;
    if (!edVerify(null, msg, key, s.sig)) throw new Error('file signature invalid');
  }
  return s.trusted;
}

// ------------------------------------------------------------------ manifest
const conf = () => JSON.parse(readFileSync(join(ROOT, 'src-tauri/tauri.conf.json'), 'utf8'));
const TARGETS = (v) => [
  // [manifest keys, file name]: the updater looks for {os}-{arch}-{installer} first, then {os}-{arch}.
  [['windows-x86_64-nsis', 'windows-x86_64'], `Halo_${v}_x64-setup.exe`],
  [['windows-x86_64-msi'], `Halo_${v}_x64_en-US.msi`],
  [['linux-x86_64-appimage', 'linux-x86_64'], `Halo_${v}_amd64.AppImage`],
];

export function buildManifest({ version, dir, repo = 'GreyWolf1244/halo', notes = '', pubkey = conf().plugins.updater.pubkey, pubDate = new Date().toISOString() }) {
  const platforms = {};
  for (const [keys, file] of TARGETS(version)) {
    const sigPath = join(dir, `${file}.sig`);
    if (!existsSync(sigPath)) throw new Error(`missing ${file}.sig in ${dir}`);
    const signature = readFileSync(sigPath, 'utf8').trim();
    const filePath = join(dir, file);
    checkSig(pubkey, signature, existsSync(filePath) ? readFileSync(filePath) : null);
    const url = `https://github.com/${repo}/releases/download/v${version}/${file}`;
    for (const k of keys) platforms[k] = { signature, url };
  }
  return { version, notes, pub_date: pubDate.replace(/\.\d+Z$/, 'Z'), platforms };
}

export function verifyManifest(m, { pubkey = conf().plugins.updater.pubkey, dir, version } = {}) {
  if (!/^\d+\.\d+\.\d+(-[\w.]+)?$/.test(m.version)) throw new Error(`bad version ${m.version}`);
  if (version && m.version !== version) throw new Error(`manifest is ${m.version}, expected ${version}`);
  for (const [keys, file] of TARGETS(m.version)) for (const k of keys) {
    const p = m.platforms?.[k];
    if (!p) throw new Error(`no ${k}`);
    if (!p.url.startsWith('https://') || !p.url.endsWith(`/v${m.version}/${file}`)) throw new Error(`${k}: url ${p.url}`);
    const fp = dir && join(dir, file);
    checkSig(pubkey, p.signature, fp && existsSync(fp) ? readFileSync(fp) : null);
  }
  return true;
}

// ------------------------------------------------------------------ self-test (CI)
function selfTest() {
  const c = conf();
  const u = c.plugins?.updater;
  if (!u) throw new Error('tauri.conf.json: plugins.updater missing');
  parsePub(u.pubkey);
  if (u.endpoints?.[0] !== 'https://github.com/GreyWolf1244/halo/releases/download/uplink/latest.json') throw new Error(`endpoint ${u.endpoints?.[0]}`);
  if (u.windows?.installMode !== 'passive') throw new Error('windows installMode must be passive');
  if (c.bundle.createUpdaterArtifacts !== true) throw new Error('bundle.createUpdaterArtifacts must be true (Windows .sig files)');
  const pkg = JSON.parse(readFileSync(join(ROOT, 'package.json'), 'utf8'));
  if (pkg.version !== c.version) throw new Error(`package.json ${pkg.version} != tauri.conf.json ${c.version}`);
  if (!new RegExp(`^version = "${c.version}"`, 'm').test(readFileSync(join(ROOT, 'src-tauri/Cargo.toml'), 'utf8'))) throw new Error('Cargo.toml version differs');

  // Round trip with a throwaway key in minisign/Tauri format.
  const { publicKey, privateKey } = generateKeyPairSync('ed25519');
  const pk = publicKey.export({ format: 'der', type: 'spki' }).subarray(12);
  const keyId = Buffer.from('0123456789abcdef', 'hex');
  const pub = Buffer.from(`untrusted comment: minisign public key\n${Buffer.concat([Buffer.from('Ed'), keyId, pk]).toString('base64')}\n`).toString('base64');
  const dir = mkdtempSync(join(tmpdir(), 'uplink-'));
  const v = '9.9.9';
  for (const [, file] of TARGETS(v)) {
    const data = Buffer.from(`fake ${file}`);
    writeFileSync(join(dir, file), data);
    const sig = edSign(null, createHash('blake2b512').update(data).digest(), privateKey);
    const trusted = `timestamp:1\tfile:${file}`;
    const global = edSign(null, Buffer.concat([sig, Buffer.from(trusted)]), privateKey);
    const txt = `untrusted comment: signature from tauri secret key\n${Buffer.concat([Buffer.from('ED'), keyId, sig]).toString('base64')}\ntrusted comment: ${trusted}\n${global.toString('base64')}\n`;
    writeFileSync(join(dir, `${file}.sig`), Buffer.from(txt).toString('base64'));
  }
  const m = buildManifest({ version: v, dir, notes: 'n', pubkey: pub });
  verifyManifest(m, { pubkey: pub, dir, version: v });
  if (Object.keys(m.platforms).length !== 5) throw new Error('expected 5 platform keys');
  // A tampered file or a foreign key must fail.
  writeFileSync(join(dir, `Halo_${v}_amd64.AppImage`), 'tampered');
  let failed = false;
  try { verifyManifest(m, { pubkey: pub, dir }); } catch { failed = true; }
  if (!failed) throw new Error('tampered file passed');
  failed = false;
  try { verifyManifest(m, { pubkey: u.pubkey }); } catch { failed = true; }
  if (!failed) throw new Error('foreign key passed');
  console.log('uplink self-test ok: updater config, manifest build/verify, signature checks');
}

// ------------------------------------------------------------------ cli
const cmd = process.argv[2];
if (cmd === 'self-test') selfTest();
else if (cmd === 'build') {
  const notesFile = args.notes || join(ROOT, 'uplink-notes.md');
  const notes = existsSync(notesFile) ? readFileSync(notesFile, 'utf8').trim() : '';
  const m = buildManifest({ version: args.version, dir: args.dir, repo: args.repo, notes });
  writeFileSync(args.out || 'latest.json', JSON.stringify(m, null, 2) + '\n');
  console.log(`wrote ${args.out || 'latest.json'}: Halo ${m.version}, ${Object.keys(m.platforms).join(', ')}`);
} else if (cmd === 'verify') {
  const m = JSON.parse(readFileSync(args.manifest, 'utf8'));
  verifyManifest(m, { dir: args.dir, version: args.version });
  console.log(`manifest ok: Halo ${m.version}${args.dir ? ' (files checked)' : ''}`);
} else if (cmd) { console.error('usage: uplink-manifest.mjs build|verify|self-test'); process.exit(2); }
