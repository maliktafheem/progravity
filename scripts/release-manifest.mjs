import { readFile, stat, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const releases = 'https://github.com/maliktafheem/progravity-releases/releases/download';

/** The `latest.json` a release publishes: what `src-tauri/src/update.rs` reads. */
export function buildManifest(version, notes, signature, date = new Date()) {
  return {
    version,
    notes: notes.trim(),
    pub_date: date.toISOString(),
    platforms: {
      'windows-x86_64': { signature, url: `${releases}/v${version}/Progravity_${version}_x64-setup.exe` },
    },
  };
}

export async function writeManifest(directory, version, notesFile) {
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

  const output = join(directory, 'latest.json');
  await writeFile(output, `${JSON.stringify(buildManifest(version, notes, signature), null, 2)}\n`);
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
