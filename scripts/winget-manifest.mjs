// WinGet manifests for a new Progravity version, made from the newest ones in docs/winget, which passed
// `winget validate`: only the version, the installer's address and hash, and the release date change.
// Usage: node scripts/winget-manifest.mjs <version> <installer-sha256> [<release-date YYYY-MM-DD>]
import { mkdir, readdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const PACKAGE_ID = 'Progravity.Progravity';
const root = fileURLToPath(new URL('..', import.meta.url));
export const MANIFESTS = join(root, 'docs', 'winget', 'manifests', 'p', 'Progravity', 'Progravity');
const VERSION = /^\d+\.\d+\.\d+$/;

/** `files`: the previous version's manifests by name. Returns the new version's. */
export function buildWingetManifests(files, previous, version, sha256, date) {
  if (!VERSION.test(version)) throw new Error(`Invalid version: ${version}`);
  const hash = String(sha256 || '').trim().toUpperCase();
  if (!/^[0-9A-F]{64}$/.test(hash)) throw new Error('WinGet manifest requires a 64-character SHA-256 hex digest.');
  if (!/^\d{4}-\d{2}-\d{2}$/.test(date)) throw new Error(`Invalid release date: ${date}`);
  const old = new RegExp(`(?<![\\d.])${previous.replaceAll('.', '\\.')}(?![\\d.])`, 'g');
  return Object.fromEntries(Object.entries(files).map(([name, text]) => [name, text
    .replace(old, version)
    .replace(/(InstallerSha256: )[0-9A-F]{64}/, `$1${hash}`)
    .replace(/(ReleaseDate: )\d{4}-\d{2}-\d{2}/, `$1${date}`)]));
}

const newer = (a, b) => { const [x, y] = [a, b].map(v => v.split('.').map(Number)); return x[0] - y[0] || x[1] - y[1] || x[2] - y[2]; };

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [version, sha256, date = new Date().toISOString().slice(0, 10)] = process.argv.slice(2);
  if (!version || !sha256) {
    console.error('Usage: node scripts/winget-manifest.mjs <version> <installer-sha256> [<release-date YYYY-MM-DD>]');
    process.exit(1);
  }
  const previous = (await readdir(MANIFESTS)).filter(v => VERSION.test(v) && v !== version).sort(newer).at(-1);
  const names = (await readdir(join(MANIFESTS, previous))).filter(n => n.startsWith(PACKAGE_ID));
  const files = Object.fromEntries(await Promise.all(names.map(async n => [n, await readFile(join(MANIFESTS, previous, n), 'utf8')])));
  const dir = join(MANIFESTS, version);
  await mkdir(dir, { recursive: true });
  for (const [name, text] of Object.entries(buildWingetManifests(files, previous, version, sha256, date))) await writeFile(join(dir, name), text);
  console.log(`Wrote ${names.length} WinGet manifests for ${version}, from ${previous}, to ${dir}`);
}
