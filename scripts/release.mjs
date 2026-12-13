import { execFileSync, execSync, spawnSync } from 'node:child_process';
import { readFile, stat } from 'node:fs/promises';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { writeManifest } from './release-manifest.mjs';
import { checkBundle, checkRemote, describe, readConfig, report, runChecks, updaterChecks } from './updater-check.mjs';
import { checkKey, tauriSign } from './updater-key.mjs';

const repository = 'maliktafheem/progravity-releases';
const usage = 'Usage: node scripts/release.mjs <release-notes-file> [--publish | --dry-run] [--require-signing]';

const statOrNull = path => stat(path, { bigint: true }).catch(error => {
  if (error.code === 'ENOENT') return null;
  throw error;
});

/**
 * Windows code signing (R10) is opt-in and reads only non-secret settings from the environment:
 * PROGRAVITY_SIGN_THUMBPRINT (a certificate in the Windows store or on its hardware token) with
 * PROGRAVITY_SIGN_TIMESTAMP_URL, or PROGRAVITY_SIGN_COMMAND, a JSON array such as
 * ["trusted-signing-cli", "-e", "<endpoint>", "-a", "<account>", "-c", "<profile>", "%1"].
 * Credentials stay with the certificate store or the signing tool, never here.
 * Returns the Tauri config to merge, or null for an unsigned build.
 */
export function signingConfig(env) {
  const thumbprint = env.PROGRAVITY_SIGN_THUMBPRINT?.replaceAll(/\s/g, '');
  const command = env.PROGRAVITY_SIGN_COMMAND?.trim();
  const timestamp = env.PROGRAVITY_SIGN_TIMESTAMP_URL?.trim();
  if (thumbprint && command) throw new Error('Set PROGRAVITY_SIGN_THUMBPRINT or PROGRAVITY_SIGN_COMMAND, not both.');
  if (thumbprint) {
    if (!/^[0-9a-f]{40}$/i.test(thumbprint)) throw new Error('PROGRAVITY_SIGN_THUMBPRINT must be the certificate\'s 40-character SHA-1 thumbprint.');
    let url;
    try { url = new URL(timestamp ?? ''); } catch { url = null; }
    if (!url || !/^https?:$/.test(url.protocol)) {
      throw new Error('Set PROGRAVITY_SIGN_TIMESTAMP_URL to your certificate seller\'s RFC 3161 timestamp server.');
    }
    return { thumbprint: thumbprint.toUpperCase(), config: { bundle: { windows: {
      certificateThumbprint: thumbprint.toUpperCase(), digestAlgorithm: 'sha256', timestampUrl: url.href, tsp: true,
    } } } };
  }
  if (command) {
    let parts;
    try { parts = JSON.parse(command); } catch { parts = null; }
    if (!Array.isArray(parts) || parts.length < 2 || !parts.every(part => typeof part === 'string' && part) ||
      !parts.slice(1).includes('%1')) {
      throw new Error('PROGRAVITY_SIGN_COMMAND must be a JSON array of strings: the program, then its arguments with "%1" for the file.');
    }
    return { thumbprint: null, config: { bundle: { windows: { signCommand: { cmd: parts[0], args: parts.slice(1) } } } } };
  }
  if (timestamp) throw new Error('PROGRAVITY_SIGN_TIMESTAMP_URL is set without PROGRAVITY_SIGN_THUMBPRINT.');
  return null;
}

/** Checks Get-AuthenticodeSignature results: valid, timestamped and, if known, from the expected certificate. */
export function checkAuthenticode(results, thumbprint) {
  const list = Array.isArray(results) ? results : [results];
  if (!list.length) throw new Error('No Authenticode results.');
  for (const { Path, Status, Thumbprint, Timestamped } of list) {
    if (Status !== 'Valid') throw new Error(`${Path} is not validly code signed (${Status}).`);
    if (!Timestamped) throw new Error(`${Path} has no timestamp, so its signature would expire with the certificate.`);
    if (thumbprint && Thumbprint?.toUpperCase() !== thumbprint) {
      throw new Error(`${Path} was signed by certificate ${Thumbprint}, not ${thumbprint}.`);
    }
  }
  return list.length;
}

function authenticode(root, files) {
  const script = '$ErrorActionPreference = "Stop"; @($env:PROGRAVITY_SIGNED_FILES | ConvertFrom-Json) | ForEach-Object { ' +
    '$s = Get-AuthenticodeSignature -LiteralPath $_; [pscustomobject]@{ Path = $_; Status = [string]$s.Status; ' +
    'Thumbprint = $s.SignerCertificate.Thumbprint; Timestamped = $null -ne $s.TimeStamperCertificate } } | ConvertTo-Json -Compress';
  const output = execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', script],
    { cwd: root, encoding: 'utf8', env: { ...process.env, PROGRAVITY_SIGNED_FILES: JSON.stringify(files) } });
  return JSON.parse(output);
}

function checkClean(git) {
  if (git('status', '--porcelain=v1', '--untracked-files=all').trim()) {
    throw new Error('Commit or move all worktree changes before building a release.');
  }
}

function checkOnOrigin(git) {
  if (!git('branch', '-r', '--contains', 'HEAD', '--no-color').split(/\r?\n/)
    .some(line => /^origin\/(?!HEAD(?:\s|$))\S+$/.test(line.trim()))) {
    throw new Error('HEAD must be on an origin branch. Push the release commit and refresh origin refs first.');
  }
}

/**
 * The release version: the same in tauri.conf.json, Cargo.toml's [package], the root package.json
 * and ui/package.json when it declares one. Returns it and whether ui/package.json declares one.
 */
export async function releaseVersion(root) {
  const [tauri, cargo, npm, ui] = await Promise.all(
    ['src-tauri/tauri.conf.json', 'src-tauri/Cargo.toml', 'package.json', 'ui/package.json']
      .map(file => readFile(join(root, file), 'utf8').catch(error => {
        if (error.code === 'ENOENT' && file.startsWith('ui/')) return '{}';
        throw error;
      })),
  );
  const { version } = JSON.parse(tauri);
  const cargoPackage = cargo.split(/^[ \t]*\[/m).find(section => /^package\][ \t]*(?:#.*)?\r?\n/.test(section));
  const cargoVersion = /^[ \t]*version[ \t]*=[ \t]*"([^"\r\n]+)"[ \t]*(?:#.*)?$/m.exec(cargoPackage ?? '')?.[1];
  const uiVersion = JSON.parse(ui).version;
  if (typeof version !== 'string' || !/^\d+\.\d+\.\d+(?:[-+][\w.+-]+)?$/.test(version) ||
    version !== cargoVersion || version !== JSON.parse(npm).version || (uiVersion !== undefined && uiVersion !== version)) {
    throw new Error('Release versions must match in tauri.conf.json, Cargo.toml, package.json and ui/package.json (if it has one).');
  }
  return { version, ui: uiVersion !== undefined };
}

/** CHANGELOG.md must have a `## <version>` section with something in it. */
export async function checkChangelog(root, version) {
  const text = await readFile(join(root, 'CHANGELOG.md'), 'utf8').catch(error => {
    if (error.code === 'ENOENT') throw new Error('There is no CHANGELOG.md.');
    throw error;
  });
  const escaped = version.replaceAll(/[.+]/g, '\\$&');
  const heading = new RegExp(`^## \\[?v?${escaped}\\]?(?:[ \\t][^\\r\\n]*)?\\r?$`, 'm').exec(text);
  if (!heading) throw new Error(`CHANGELOG.md has no "## ${version}" section.`);
  const body = text.slice(heading.index + heading[0].length).split(/^## /m)[0];
  if (!body.trim()) throw new Error(`CHANGELOG.md's ${version} section is empty.`);
  return body.split(/\r?\n/).filter(line => /^\s*[-*] /.test(line)).length;
}

async function checkNotes(notesFile, keyFile) {
  const notes = await statOrNull(notesFile);
  if (!notes?.isFile() || !notes.size) throw new Error('Pass a non-empty release notes file.');
  const key = await statOrNull(keyFile);
  if (key && notes.ino === key.ino && notes.dev === key.dev) throw new Error('Release notes cannot be the updater key.');
  const text = await readFile(notesFile, 'utf8');
  if (!text.trim()) throw new Error('Pass a non-empty release notes file.');
  return text;
}

async function checkKeyFile(keyFile) {
  if (!(await statOrNull(keyFile))?.isFile()) throw new Error('The updater signing key file is missing.');
}

export async function preflight(root, notesFile, keyFile, git) {
  checkClean(git);
  checkOnOrigin(git);
  const { version } = await releaseVersion(root);
  await checkChangelog(root, version);
  await checkNotes(notesFile, keyFile);
  await checkKeyFile(keyFile);
  return version;
}

/** Windows code signing as release() would set it up; throws where release() would stop. */
function signingFor(env, platform, requireSigning) {
  const signing = signingConfig(env);
  if (requireSigning && !signing) {
    throw new Error('--require-signing: set PROGRAVITY_SIGN_THUMBPRINT and PROGRAVITY_SIGN_TIMESTAMP_URL, or PROGRAVITY_SIGN_COMMAND.');
  }
  if (signing && platform !== 'win32') throw new Error('Windows code signing runs only on Windows.');
  return signing;
}

/**
 * Every check release() makes before and after its build, without building, signing an installer,
 * running the test suites or publishing. Never stops at the first failure. The key check signs only
 * a throwaway file, as release() does, and runs only when the key file is there.
 */
export async function dryRun(root, { notesFile, keyFile, git, env, platform, requireSigning, sign, bundleDirectory }) {
  const config = await readConfig(root);
  const version = config.version;
  const notes = await checkNotes(notesFile, keyFile).catch(() => null);
  return runChecks([
    ['worktree is clean', () => { checkClean(git); return 'nothing uncommitted or untracked'; }],
    ['HEAD is on an origin branch', () => { checkOnOrigin(git); return 'pushed'; }],
    ['versions agree', async () => {
      const found = await releaseVersion(root);
      return `${found.version} in tauri.conf.json, Cargo.toml and package.json` +
        (found.ui ? ' and ui/package.json' : '; ui/package.json has no version');
    }],
    ['changelog has the version', async () => {
      const entries = await checkChangelog(root, version);
      return `${entries} ${entries === 1 ? 'entry' : 'entries'} under ${version}`;
    }],
    ['release notes file', async () => {
      const lines = (await checkNotes(notesFile, keyFile)).trim().split(/\r?\n/).length;
      return `${lines} ${lines === 1 ? 'line' : 'lines'}`;
    }],
    ['Windows code signing', () => {
      const signing = signingFor(env, platform, requireSigning);
      if (!signing) return 'off: users will see SmartScreen\'s warning (ADR 0020)';
      return signing.thumbprint ? `on, certificate ${signing.thumbprint}` : 'on, with PROGRAVITY_SIGN_COMMAND';
    }],
    ...updaterChecks(config, version, notes, bundleDirectory),
    ['updater key matches the app', async () => {
      await checkKeyFile(keyFile);
      return `signed a throwaway file with key ${await checkKey(keyFile, config.pubkey, sign)}`;
    }],
  ]);
}

function displayGh(args) {
  console.log('gh ' + args.map(arg => /^[\w./@=:-]+$/.test(arg) ? arg : `'${arg.replaceAll(/['‘’]/g, '$&$&')}'`).join(' '));
}

function publishRelease(root, createRepo, createRelease) {
  const env = { ...process.env, GH_HOST: 'github.com', GH_PROMPT_DISABLED: '1' };
  const result = spawnSync('gh', ['api', '--hostname', 'github.com', '--include', `repos/${repository}`],
    { cwd: root, env, encoding: 'utf8' });
  if (result.error) throw result.error;
  if (result.status === 0) {
    const { full_name, visibility } = JSON.parse(result.stdout.replace(/^[\s\S]*?\r?\n\r?\n/, ''));
    if (full_name?.toLowerCase() !== repository || visibility !== 'public') {
      throw new Error(`Publishing requires the public repository ${repository}.`);
    }
  } else if (/^HTTP\/[\d.]+ 404\b/.test(result.stdout)) {
    execFileSync('gh', createRepo, { cwd: root, env, stdio: 'inherit' });
  } else {
    throw new Error(`Could not check the releases repository. ${result.stderr.trim()}`);
  }
  execFileSync('gh', createRelease, { cwd: root, env, stdio: 'inherit' });
}

export function parseArgs([notes, ...flags]) {
  const known = ['--publish', '--require-signing', '--dry-run'];
  if (!notes || notes.startsWith('-') || flags.some(flag => !known.includes(flag)) || new Set(flags).size !== flags.length ||
    (flags.includes('--publish') && flags.includes('--dry-run'))) {
    throw new Error(usage);
  }
  return {
    notes, publish: flags.includes('--publish'), requireSigning: flags.includes('--require-signing'), dryRun: flags.includes('--dry-run'),
  };
}

async function release(args) {
  const { notes, publish, requireSigning, dryRun: dry } = parseArgs(args);
  const root = fileURLToPath(new URL('../', import.meta.url));
  const notesFile = resolve(notes);
  const keyFile = join(homedir(), '.tauri', 'progravity-updater.key');
  const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' });
  const tauriDir = join(root, 'src-tauri');
  const directory = 'src-tauri/target/release/bundle/nsis';
  if (dry) {
    const results = await dryRun(root, {
      notesFile, keyFile, git, env: process.env, platform: process.platform, requireSigning,
      sign: (key, file, signedVersion) => tauriSign(root, key, file, signedVersion), bundleDirectory: join(root, directory),
    });
    console.log(`Release dry run: nothing is built, signed, tested or published.\n${report(results)}`);
    if (results.some(result => result.status === 'fail')) process.exitCode = 1;
    return;
  }
  const signing = signingFor(process.env, process.platform, requireSigning);
  const version = await preflight(root, notesFile, keyFile, git);
  const { pubkey, endpoint } = await readConfig(root);
  const keyId = await checkKey(keyFile, pubkey, (key, file, signedVersion) => tauriSign(root, key, file, signedVersion));
  console.log(`The updater key matches the app's public key ${keyId}.`);
  console.log(signing
    ? 'Windows code signing is on.'
    : 'Windows code signing is off: users will see SmartScreen\'s warning (ADR 0020).');

  execFileSync('cargo', ['test'], { cwd: tauriDir, stdio: 'inherit' });
  execSync('npm test', { cwd: join(root, 'ui'), stdio: 'inherit' });
  execFileSync(process.execPath, ['--test', 'scripts/node.test.mjs', 'src-tauri/relay/worker.test.mjs'],
    { cwd: root, stdio: 'inherit' });

  const build = [join(root, 'node_modules', '@tauri-apps', 'cli', 'tauri.js'), 'build'];
  if (signing) build.push('--config', JSON.stringify(signing.config));
  execFileSync(process.execPath, build, {
    cwd: root,
    stdio: 'inherit',
    env: {
      ...process.env,
      TAURI_SIGNING_PRIVATE_KEY: keyFile,
      TAURI_SIGNING_PRIVATE_KEY_PASSWORD: '',
      CARGO_TARGET_DIR: join(tauriDir, 'target'),
    },
  });

  const installer = `${directory}/Progravity_${version}_x64-setup.exe`;
  await writeManifest(join(root, directory), version, notesFile);
  const local = await checkBundle(join(root, directory), version, pubkey);
  console.log(`${installer} passed the updater check.\n${describe(local)}`);
  if (signing) {
    const files = [join(root, installer), join(tauriDir, 'target', 'release', 'progravity.exe')];
    console.log(`Authenticode: ${checkAuthenticode(authenticode(root, files), signing.thumbprint)} files validly signed and timestamped.`);
  }

  const createRepo = ['repo', 'create', repository, '--public', '--add-readme'];
  const createRelease = ['release', 'create', `v${version}`, installer, `${installer}.sig`, `${directory}/latest.json`,
    '--repo', `github.com/${repository}`, '--latest', '--notes-file', notesFile];
  console.log('Run from the repository root. Create the public releases repository if it is missing.');
  displayGh(createRepo);
  console.log('Publish the installer and updater files.');
  displayGh(createRelease);
  if (!publish) return;
  publishRelease(root, createRepo, createRelease);
  try {
    const remote = await checkRemote(endpoint, pubkey, version);
    if (remote.sha256 !== local.sha256) throw new Error('The published installer differs from the local build.');
    console.log(`The published release passed the updater check at ${endpoint}.`);
  } catch (error) {
    throw new Error(`Published, but the updater check of the release failed: ${error.message}\n` +
      `Retry in a few minutes with: node scripts/updater-check.mjs --remote --expect ${version}`);
  }
}

if (import.meta.main) {
  try {
    await release(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
