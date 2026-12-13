// Checks what the in-app updater will check, without the private key: the minisign
// signature of the NSIS installer against the public key built into the app, the version
// bound into that signature (`requireSignedVersion`), and the `latest.json` fields that
// `src-tauri/src/update.rs` relies on. Works on the local bundle or the published release.
import { createHash, createPublicKey, verify } from 'node:crypto';
import { readFile, stat } from 'node:fs/promises';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { bridgeRepository, bridgeVersion, buildManifest, downloadsOf, endpointOf, releases, repository } from './release-manifest.mjs';

export { releases };
export const manifestEndpoint = endpointOf(repository);
/** Where v1.0.0 looks for updates; see `bridgeRepository`. */
export const bridgeEndpoint = endpointOf(bridgeRepository);
export const bridgeReleases = downloadsOf(bridgeRepository);
const usage = 'Usage: node scripts/updater-check.mjs [--remote [--expect <version>] | --bridge [--expect <version>] | --dry-run]';
const platform = 'windows-x86_64';
const versionPattern = /^\d+\.\d+\.\d+(?:[-+][\w.+-]+)?$/;

export const installerName = version => `Progravity_${version}_x64-setup.exe`;
export const installerUrl = (version, base = releases) => `${base}/v${version}/${installerName(version)}`;

function decodeBox(base64, what) {
  const text = Buffer.from(base64.trim(), 'base64').toString('utf8');
  const lines = text.split(/\r?\n/);
  if (!lines[0]?.startsWith('untrusted comment:')) throw new Error(`The ${what} is not a minisign ${what}.`);
  return lines;
}

/** Decodes the base64 minisign public key Tauri keeps in `plugins.updater.pubkey`. */
export function parsePublicKey(pubkey) {
  if (typeof pubkey !== 'string' || !pubkey.trim()) throw new Error('The updater public key is missing.');
  const raw = Buffer.from(decodeBox(pubkey, 'public key')[1] ?? '', 'base64');
  if (raw.length !== 42 || raw.subarray(0, 2).toString('latin1') !== 'Ed') {
    throw new Error('The updater public key is not an Ed25519 minisign key.');
  }
  const x = raw.subarray(10).toString('base64url');
  return {
    keyId: Buffer.from(raw.subarray(2, 10)).reverse().toString('hex').toUpperCase(),
    rawKeyId: raw.subarray(2, 10),
    key: createPublicKey({ key: { kty: 'OKP', crv: 'Ed25519', x }, format: 'jwk' }),
  };
}

/**
 * Verifies a Tauri updater signature (base64 of a minisign signature file) over `data`,
 * including the global signature over the trusted comment. Returns the trusted comment's fields.
 */
export function verifySignature(data, signature, pubkey) {
  const { key, keyId, rawKeyId } = parsePublicKey(pubkey);
  if (typeof signature !== 'string' || !signature.trim()) throw new Error('The updater signature is empty.');
  const lines = decodeBox(signature, 'signature');
  const raw = Buffer.from(lines[1] ?? '', 'base64');
  const trusted = /^trusted comment: (.*)$/.exec(lines[2] ?? '')?.[1];
  const global = Buffer.from(lines[3] ?? '', 'base64');
  if (raw.length !== 74 || trusted === undefined || global.length !== 64) {
    throw new Error('The updater signature is malformed.');
  }
  const algorithm = raw.subarray(0, 2).toString('latin1');
  if (algorithm !== 'Ed' && algorithm !== 'ED') throw new Error('The updater signature uses an unknown algorithm.');
  if (!raw.subarray(2, 10).equals(rawKeyId)) {
    const signedBy = Buffer.from(raw.subarray(2, 10)).reverse().toString('hex').toUpperCase();
    throw new Error(`Signed with updater key ${signedBy}, but the app trusts key ${keyId}.`);
  }
  const signed = algorithm === 'ED' ? createHash('blake2b512').update(data).digest() : data;
  const signatureBytes = raw.subarray(10);
  if (!verify(null, signed, key, signatureBytes)) {
    throw new Error('The updater signature does not match this installer.');
  }
  if (!verify(null, Buffer.concat([signatureBytes, Buffer.from(trusted, 'utf8')]), key, global)) {
    throw new Error('The signature\'s trusted comment was changed after signing.');
  }
  const fields = Object.fromEntries(trusted.split('\t').map(part => {
    const at = part.indexOf(':');
    return at < 0 ? [part, ''] : [part.slice(0, at), part.slice(at + 1)];
  }));
  return { keyId, prehashed: algorithm === 'ED', trusted, fields };
}

/** Checks a parsed `latest.json` against what the app accepts (downloads only from `base`); returns its platform entry. */
export function checkManifest(manifest, version, base = releases) {
  if (!manifest || typeof manifest !== 'object') throw new Error('latest.json is not a JSON object.');
  if (typeof manifest.version !== 'string' || !versionPattern.test(manifest.version.replace(/^v/, ''))) {
    throw new Error('latest.json has no valid version.');
  }
  const announced = manifest.version.replace(/^v/, '');
  if (version !== undefined && announced !== version) {
    throw new Error(`latest.json announces ${announced}, expected ${version}.`);
  }
  if (typeof manifest.notes !== 'string' || !manifest.notes.trim()) throw new Error('latest.json has no release notes.');
  if (typeof manifest.pub_date !== 'string' || Number.isNaN(Date.parse(manifest.pub_date))) {
    throw new Error('latest.json has no valid pub_date.');
  }
  const entries = Object.keys(manifest.platforms ?? {});
  if (entries.length !== 1 || entries[0] !== platform) {
    throw new Error(`latest.json must list exactly one platform, ${platform}.`);
  }
  const entry = manifest.platforms[platform];
  if (typeof entry?.signature !== 'string' || !entry.signature.trim()) throw new Error('latest.json has no signature.');
  if (entry.url !== installerUrl(announced, base)) {
    throw new Error(`latest.json points to ${entry.url}; the app only downloads ${installerUrl(announced, base)}.`);
  }
  return { version: announced, ...entry };
}

/** Checks the installer bytes against the manifest's signature and the signed version. */
export function checkInstaller(data, entry, pubkey) {
  const result = verifySignature(data, entry.signature, pubkey);
  if (result.fields.version !== entry.version) {
    throw new Error(result.fields.version
      ? `The signature is bound to version ${result.fields.version}, but latest.json announces ${entry.version}.`
      : 'The signature carries no version; the app requires a signed version.');
  }
  if (result.fields.file !== undefined && result.fields.file !== installerName(entry.version)) {
    throw new Error(`The signature was made for ${result.fields.file}, not ${installerName(entry.version)}.`);
  }
  return {
    ...result,
    size: data.length,
    sha256: createHash('sha256').update(data).digest('hex'),
  };
}

/** Checks the freshly built bundle in `directory` (installer, `.sig` and `latest.json`). */
export async function checkBundle(directory, version, pubkey) {
  const installer = join(directory, installerName(version));
  const [data, signature, manifestText] = await Promise.all([
    readFile(installer),
    readFile(`${installer}.sig`, 'utf8'),
    readFile(join(directory, 'latest.json'), 'utf8'),
  ]);
  if (!data.length) throw new Error('The NSIS installer is empty.');
  const entry = checkManifest(JSON.parse(manifestText), version);
  if (entry.signature !== signature.trim()) throw new Error('latest.json\'s signature differs from the installer\'s .sig file.');
  return checkInstaller(data, entry, pubkey);
}

async function download(url, fetchImpl, kind) {
  if (!url.startsWith('https://')) throw new Error(`Refusing a non-HTTPS ${kind} address.`);
  const response = await fetchImpl(url, { redirect: 'follow' });
  if (!response.ok) throw new Error(`Downloading the ${kind} failed: HTTP ${response.status}.`);
  if (response.url && !response.url.startsWith('https://')) throw new Error(`The ${kind} was redirected off HTTPS.`);
  return Buffer.from(await response.arrayBuffer());
}

/** Checks the published release exactly as an installed copy would see it. */
export async function checkRemote(endpoint, pubkey, expect, fetchImpl = fetch, base = releases) {
  const manifest = JSON.parse((await download(endpoint, fetchImpl, 'manifest')).toString('utf8'));
  const entry = checkManifest(manifest, expect, base);
  const data = await download(entry.url, fetchImpl, 'installer');
  return { version: entry.version, ...checkInstaller(data, entry, pubkey) };
}

export async function readConfig(root) {
  const config = JSON.parse(await readFile(join(root, 'src-tauri', 'tauri.conf.json'), 'utf8'));
  const updater = config.plugins?.updater;
  return {
    version: config.version,
    pubkey: updater?.pubkey,
    endpoint: updater?.endpoints?.[0],
    endpoints: updater?.endpoints,
    requireSignedVersion: updater?.requireSignedVersion,
  };
}

/**
 * Runs named checks in order without stopping at the first failure. A check returns its detail,
 * or `{ skip }` with the reason it could not run here; a thrown error is a failure.
 */
export async function runChecks(checks) {
  const results = [];
  for (const [name, check] of checks) {
    try {
      const value = await check();
      results.push(value !== null && typeof value === 'object' && 'skip' in value
        ? { name, status: 'skip', detail: value.skip }
        : { name, status: 'ok', detail: value ?? '' });
    } catch (error) {
      results.push({ name, status: 'fail', detail: error.message });
    }
  }
  return results;
}

/** One line per check, then a summary. */
export function report(results) {
  const mark = { ok: 'ok  ', skip: 'skip', fail: 'FAIL' };
  const lines = results.map(({ name, status, detail }) => `${mark[status]}  ${name}${detail ? `: ${detail}` : ''}`);
  const failed = results.filter(result => result.status === 'fail').length;
  const skipped = results.filter(result => result.status === 'skip').length;
  lines.push(failed
    ? `${failed} of ${results.length} checks failed.`
    : `All ${results.length - skipped} checks passed${skipped ? `, ${skipped} skipped` : ''}.`);
  return lines.join('\n');
}

const missingAsNull = error => {
  if (error.code === 'ENOENT') return null;
  throw error;
};

/**
 * The updater checks a dry run makes, offline: the public key and address the app trusts, the
 * `latest.json` a release would write for `version` (with `notes`, or skipped without them), and
 * the local bundle's signature when a build of `version` is already in `bundleDirectory`.
 */
export function updaterChecks(config, version, notes, bundleDirectory) {
  return [
    ['updater public key', () => `minisign key ${parsePublicKey(config.pubkey).keyId}`],
    ['updater address', () => {
      if (!Array.isArray(config.endpoints) || config.endpoints.length !== 1 || config.endpoints[0] !== manifestEndpoint) {
        throw new Error(`tauri.conf.json must list exactly one updater endpoint, ${manifestEndpoint}.`);
      }
      if (config.requireSignedVersion !== true) throw new Error('tauri.conf.json must set requireSignedVersion, so a signature binds its version.');
      return `${manifestEndpoint}, signed version required`;
    }],
    ['updater manifest shape', () => {
      if (notes === null) return { skip: 'no release notes to put in it' };
      const entry = checkManifest(buildManifest(version, notes, 'signature from the build'), version);
      return `latest.json for ${entry.version} points to ${entry.url}`;
    }],
    ['bridge for v1.0.0', () => {
      if (version !== bridgeVersion) return { skip: `only ${bridgeVersion} is also published to ${bridgeRepository}` };
      if (notes === null) return { skip: 'no release notes to put in it' };
      const entry = checkManifest(buildManifest(version, notes, 'signature from the build', new Date(), bridgeReleases), version, bridgeReleases);
      return `also published to ${bridgeRepository}; its latest.json points to ${entry.url}`;
    }],
    ['local bundle signature', async () => {
      const installer = join(bundleDirectory, installerName(version));
      if (await stat(installer).catch(missingAsNull) === null) {
        return { skip: `no ${installerName(version)} built yet; the build signs it and checks it again` };
      }
      return describe(await checkBundle(bundleDirectory, version, config.pubkey)).replace('\n', '; ');
    }],
  ];
}

export function describe(result) {
  return [
    `Signed by updater key ${result.keyId} (${result.prehashed ? 'prehashed' : 'legacy'} minisign), version ${result.fields.version}.`,
    `${result.size} bytes, SHA-256 ${result.sha256}`,
  ].join('\n');
}

async function main(args) {
  const root = fileURLToPath(new URL('../', import.meta.url));
  const config = await readConfig(root);
  const { version, pubkey, endpoint } = config;
  if (args.length === 1 && args[0] === '--dry-run') {
    const directory = join(root, 'src-tauri', 'target', 'release', 'bundle', 'nsis');
    const results = await runChecks(updaterChecks(config, version, 'Release notes (dry run).', directory));
    console.log(`Dry run of the updater check for ${version}, offline: nothing is downloaded.\n${report(results)}`);
    if (results.some(result => result.status === 'fail')) process.exitCode = 1;
    return;
  }
  if (!args.length) {
    const directory = join(root, 'src-tauri', 'target', 'release', 'bundle', 'nsis');
    const result = await checkBundle(directory, version, pubkey).catch(error => {
      if (error.code !== 'ENOENT') throw error;
      throw new Error(`No complete ${version} bundle in ${directory} (${error.path}). Build it with scripts/release.mjs first.`);
    });
    console.log(`Updater check passed for the local ${installerName(version)}.\n${describe(result)}`);
    return;
  }
  const [flag, option, expect, ...extra] = args;
  if (!['--remote', '--bridge'].includes(flag) || extra.length || (option !== undefined && (option !== '--expect' || !expect))) {
    throw new Error(usage);
  }
  if (!endpoint) throw new Error('tauri.conf.json has no updater endpoint.');
  const [address, base] = flag === '--bridge' ? [bridgeEndpoint, bridgeReleases] : [endpoint, releases];
  const result = await checkRemote(address, pubkey, expect, fetch, base);
  console.log(`Updater check passed for the published release ${result.version} at ${address}.\n${describe(result)}`);
}

if (import.meta.main) {
  try {
    await main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
