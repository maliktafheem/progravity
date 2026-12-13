import { mkdir, readFile, stat, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { homedir } from 'node:os';

/** Releases are published in the public code repository from v1.0.1 on (owner 2026-12-13). */
export const repository = 'maliktafheem/progravity';
/**
 * v1.0.0 reads its updates from this repository and downloads only from it (`update.rs`), so the
 * first release after the move, `bridgeVersion`, is published here too. v1.0.0 updates to it,
 * and from then on reads the main repository. Never delete this repository or that release.
 */
export const bridgeRepository = 'maliktafheem/progravity-releases';
export const bridgeVersion = '1.0.1';
export const downloadsOf = repo => `https://github.com/${repo}/releases/download`;
export const endpointOf = repo => `https://github.com/${repo}/releases/latest/download/latest.json`;
export const releases = downloadsOf(repository);

/** The `latest.json` a release publishes: what `src-tauri/src/update.rs` reads. */
export function buildManifest(version, notes, signature, date = new Date(), base = releases) {
  return {
    version,
    notes: notes.trim(),
    pub_date: date.toISOString(),
    platforms: {
      'windows-x86_64': { signature, url: `${base}/v${version}/Progravity_${version}_x64-setup.exe` },
    },
  };
}

/** Writes `latest.json` next to the installer, or to `output` (the bridge copy) with downloads from `base`.
 *  The notes are published in it, so the updater key is refused as notes on every path, the command
 *  below included, not only in `release.mjs`. */
export async function writeManifest(directory, version, notesFile, base = releases, output = join(directory, 'latest.json'), keyFile = join(homedir(), '.tauri', 'progravity-updater.key')) {
  const [notesStat, key] = await Promise.all([stat(notesFile), stat(keyFile).catch(() => null)]);
  if (key && notesStat.ino === key.ino && notesStat.dev === key.dev) throw new Error('Release notes cannot be the updater key.');
  const installer = `Progravity_${version}_x64-setup.exe`;
  const installerPath = join(directory, installer);
  const [artifact, signatureFile, notes] = await Promise.all([
    stat(installerPath),
    readFile(`${installerPath}.sig`, 'utf8'),
    readFile(notesFile, 'utf8'),
  ]);
  if (!artifact.isFile() || artifact.size === 0) throw new Error('The NSIS installer is missing or empty.');
  const signature = signatureFile.trim();
  if (!signature) throw new Error('The updater signature is empty.');

  await mkdir(dirname(output), { recursive: true });
  await writeFile(output, `${JSON.stringify(buildManifest(version, notes, signature, new Date(), base), null, 2)}\n`);
  return output;
}

if (import.meta.main) {
  const [notes, ...extra] = process.argv.slice(2);
  if (!notes || extra.length) throw new Error('Usage: node scripts/release-manifest.mjs <release-notes-file>');
  const config = new URL('../src-tauri/tauri.conf.json', import.meta.url);
  const { version } = JSON.parse(await readFile(config, 'utf8'));
  const directory = fileURLToPath(new URL('target/release/bundle/nsis/', config));
  console.log(await writeManifest(directory, version, notes));
}
