// Proves a copy of the updater's private key still matches the public key built into the app,
// and makes the offline backup (ADR 0020). The key's contents are never printed or logged:
// the check signs a throwaway file with the Tauri CLI and verifies it with the public key.
import { execFileSync } from 'node:child_process';
import { copyFile, constants, mkdtemp, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { homedir, tmpdir } from 'node:os';
import { basename, join, relative, resolve, isAbsolute } from 'node:path';
import { fileURLToPath } from 'node:url';
import { readConfig, verifySignature } from './updater-check.mjs';

const usage = 'Usage: node scripts/updater-key.mjs check [<key-file>]\n       node scripts/updater-key.mjs backup <offline-folder>';
export const defaultKeyFile = () => join(homedir(), '.tauri', 'progravity-updater.key');

/** Runs `tauri signer sign` on `file` with `keyFile` and an empty password, the way release.mjs builds. */
export function tauriSign(root, keyFile, file, version) {
  const env = { ...process.env, TAURI_SIGNING_PRIVATE_KEY_PASSWORD: '' };
  delete env.TAURI_SIGNING_PRIVATE_KEY;
  delete env.TAURI_SIGNING_PRIVATE_KEY_PATH;
  execFileSync(process.execPath,
    [join(root, 'node_modules', '@tauri-apps', 'cli', 'tauri.js'), 'signer', 'sign',
      '--private-key-path', keyFile, '--password', '', '--app-version', version, file],
    { cwd: root, env, stdio: ['ignore', 'ignore', 'pipe'] });
}

/** Signs a throwaway file with `keyFile` and verifies it against `pubkey`. Returns the key ID. */
export async function checkKey(keyFile, pubkey, sign) {
  const key = await stat(keyFile).catch(error => {
    if (error.code === 'ENOENT') throw new Error(`No updater key at ${keyFile}.`);
    throw error;
  });
  if (!key.isFile() || !key.size) throw new Error(`${keyFile} is not a key file.`);
  const directory = await mkdtemp(join(tmpdir(), 'progravity-key-check-'));
  try {
    const file = join(directory, 'key-check.bin');
    const data = Buffer.from(`Progravity updater key check ${new Date().toISOString()}\n`);
    await writeFile(file, data);
    try {
      await sign(keyFile, file, '0.0.0');
    } catch (error) {
      const detail = error.stderr?.toString().trim().split(/\r?\n/).at(-1);
      throw new Error(`The Tauri CLI could not sign with ${keyFile}${detail ? `: ${detail}` : '.'}`);
    }
    const signature = await readFile(`${file}.sig`, 'utf8');
    return verifySignature(data, signature, pubkey).keyId;
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

function inside(parent, child) {
  const path = relative(parent, child);
  return path === '' || (!!path && !path.startsWith('..') && !isAbsolute(path));
}

/** Copies the key into `folder` (never over an existing file), then checks the copy. */
export async function backupKey(keyFile, folder, { root, home, pubkey, sign }) {
  const target = resolve(folder);
  const destination = join(target, basename(keyFile));
  if (inside(resolve(root), destination)) throw new Error('Do not put the key backup inside the repository.');
  if (inside(resolve(home), destination)) {
    throw new Error('Pick a folder on a USB drive, not in your user profile (OneDrive and Desktop can sync online).');
  }
  const folderStat = await stat(target).catch(() => null);
  if (!folderStat?.isDirectory()) throw new Error(`${target} is not a folder. Plug in the offline drive and pass a folder on it.`);
  await checkKey(keyFile, pubkey, sign);
  await copyFile(keyFile, destination, constants.COPYFILE_EXCL).catch(error => {
    if (error.code !== 'EEXIST') throw error;
    throw new Error(`${destination} already exists. Check it with: node scripts/updater-key.mjs check "${destination}"`);
  });
  const [original, copy] = await Promise.all([readFile(keyFile), readFile(destination)]);
  if (!original.equals(copy)) throw new Error(`The copy at ${destination} differs from the original. Delete it and try again.`);
  const keyId = await checkKey(destination, pubkey, sign);
  return { destination, keyId };
}

async function main([command, path, ...extra]) {
  const root = fileURLToPath(new URL('../', import.meta.url));
  const { pubkey } = await readConfig(root);
  const sign = (keyFile, file, version) => tauriSign(root, keyFile, file, version);
  if (command === 'check' && !extra.length) {
    const keyFile = resolve(path ?? defaultKeyFile());
    const keyId = await checkKey(keyFile, pubkey, sign);
    console.log(`${keyFile} matches the app's updater public key ${keyId}.`);
  } else if (command === 'backup' && path && !extra.length) {
    const { destination, keyId } = await backupKey(defaultKeyFile(), path, { root, home: homedir(), pubkey, sign });
    console.log(`Copied and checked: ${destination} matches the app's updater public key ${keyId}.`);
    console.log('Eject the drive and keep it offline. Do not upload the key to any cloud folder, chat or repository.');
  } else {
    throw new Error(usage);
  }
}

if (import.meta.main) {
  try {
    await main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
