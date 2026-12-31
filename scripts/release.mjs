import { execFileSync, execSync, spawnSync } from 'node:child_process';
import { readFile, stat } from 'node:fs/promises';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { checkBuilt, checkSnapshotFiles, recordBuild } from './release-source.mjs';
import { bridgeRepository, bridgeVersion, repository, writeManifest } from './release-manifest.mjs';
import { bridgeEndpoint, bridgeReleases, checkBundle, checkManifest, checkRemote, describe, installerName, readConfig, report, runChecks, updaterChecks } from './updater-check.mjs';
import { rustTests } from './rust-tests.mjs';
import { checkKey, tauriSign } from './updater-key.mjs';

const usage = 'Usage: node scripts/release.mjs <release-notes-file> [--publish | --publish-built <sha256> | --dry-run] [--require-signing]';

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
      if (!signing) return 'off: users will see SmartScreen\'s warning';
      return signing.thumbprint ? `on, certificate ${signing.thumbprint}` : 'on, with PROGRAVITY_SIGN_COMMAND';
    }],
    ...updaterChecks(config, version, notes, bundleDirectory),
    ['updater key matches the app', async () => {
      await checkKeyFile(keyFile);
      return `signed a throwaway file with key ${await checkKey(keyFile, config.pubkey, sign)}`;
    }],
  ]);
}

const ghEnv = () => ({ ...process.env, GH_HOST: 'github.com', GH_PROMPT_DISABLED: '1' });

function ghJson(root, path) {
  const result = spawnSync('gh', ['api', '--hostname', 'github.com', path], { cwd: root, env: ghEnv(), encoding: 'utf8' });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`Could not read ${path} on GitHub. ${result.stderr.trim()}`);
  return JSON.parse(result.stdout);
}

/**
 * The public repository's `main` must be this version's code snapshot (`publish-public.mjs --push`),
 * so the release tag points at exactly the code that was built. Returns that commit.
 */
export function snapshotCommit(repo, main, version) {
  if (repo.full_name?.toLowerCase() !== repository || repo.visibility !== 'public') {
    throw new Error(`Publishing requires the public repository ${repository}.`);
  }
  if (main.commit?.message !== `Progravity ${version}`) {
    throw new Error(`${repository} main is "${main.commit?.message}", not the snapshot "Progravity ${version}". ` +
      'Run node scripts/publish-public.mjs <checkout> --push first.');
  }
  return main.sha;
}

export function checkCI(runs, commit, jobs) {
  // Push and manual runs always include Linux. A pull request can skip that job.
  for (const run of runs) {
    if (run.head_sha !== commit || !['push', 'workflow_dispatch'].includes(run.event)) continue;
    if (run.conclusion === 'success') return;
    if (!run.conclusion) throw new Error('CI is still pending for this release commit.');
    // A runner allocation failure has no steps. Don't let it hide an earlier real failure.
    if (jobs(run.id).some(job => job.steps?.length)) throw new Error('CI failed on this release commit.');
  }
  return 'CI did not run on this commit. Using the local release tests that preceded the build.';
}

export function checkCli(script) {
  const files = script.split(/\r?\n/).filter(line => /^\s*File\s.*progravity-cli\.exe/i.test(line));
  if (files.length !== 1 || !/[\\/]release[\\/]progravity-cli\.exe"\s*$/i.test(files[0])) {
    throw new Error('The installer must include exactly one CLI from the release build.');
  }
}

function publishRelease(root, git, version, createRelease) {
  const commit = git('rev-parse', 'HEAD').trim();
  const actions = `repos/${repository}-dev/actions`;
  const runs = ghJson(root, `${actions}/workflows/tests.yml/runs?head_sha=${commit}`).workflow_runs;
  const warning = checkCI(runs, commit, id => ghJson(root, `${actions}/runs/${id}/jobs`).jobs);
  if (warning) console.warn(warning);
  // Large commit diffs can overflow the CLI buffer. Only the commit metadata is needed here.
  const sha = snapshotCommit(ghJson(root, `repos/${repository}`), ghJson(root, `repos/${repository}/commits/main?per_page=1`), version);
  checkSnapshotFiles(git, ghJson(root, `repos/${repository}/git/trees/${sha}?recursive=1`));
  execFileSync('gh', [...createRelease, '--target', sha], { cwd: root, env: ghEnv(), stdio: 'inherit' });
}

export function parseArgs([notes, ...flags]) {
  const at = flags.indexOf('--publish-built');
  const built = at < 0 ? null : flags.splice(at, 2)[1]?.toLowerCase();
  const known = ['--publish', '--require-signing', '--dry-run'];
  if (!notes || notes.startsWith('-') || flags.some(flag => !known.includes(flag)) || new Set(flags).size !== flags.length ||
    (built !== null && !/^[0-9a-f]{64}$/.test(built)) ||
    [built !== null, flags.includes('--publish'), flags.includes('--dry-run')].filter(Boolean).length > 1) {
    throw new Error(usage);
  }
  return {
    notes, built, publish: flags.includes('--publish'), requireSigning: flags.includes('--require-signing'), dryRun: flags.includes('--dry-run'),
  };
}

async function buildInstaller(root, tauriDir, signing, keyFile) {
  // The tests are debug builds: what only those have would otherwise be missed until after all of them.
  execFileSync('cargo', ['check', '--release', '--locked', '--no-default-features'], { cwd: tauriDir, stdio: 'inherit' });
  // Releases leave out the default features, the team's own tools: tested as developed and as shipped.
  for (const features of [[], ['--no-default-features']]) await rustTests(tauriDir, features, '1..=20');
  execSync('npm test', { cwd: join(root, 'ui'), stdio: 'inherit' });
  execFileSync(process.execPath, ['--test', 'scripts/node.test.mjs', 'src-tauri/relay/worker.test.mjs'],
    { cwd: root, stdio: 'inherit' });

  const build = [join(root, 'node_modules', '@tauri-apps', 'cli', 'tauri.js'), 'build'];
  if (signing) build.push('--config', JSON.stringify(signing.config));
  build.push('--', '--no-default-features');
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
}

async function release(args) {
  const { notes, built, publish, requireSigning, dryRun: dry } = parseArgs(args);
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
    : 'Windows code signing is off: users will see SmartScreen\'s warning.');

  if (built) {
    await checkBuilt(git, join(root, directory), installerName(version), built);
    console.log('This is the tested installer, built from this source.');
  } else {
    const commit = git('rev-parse', 'HEAD').trim();
    await buildInstaller(root, tauriDir, signing, keyFile);
    checkClean(git);
    if (git('rev-parse', 'HEAD').trim() !== commit) throw new Error('HEAD changed during the build. Build the release again.');
    await recordBuild(join(root, directory), installerName(version), commit);
  }

  checkCli(await readFile(join(tauriDir, 'target/release/nsis/x64/installer.nsi'), 'utf8'));
  const installer = `${directory}/${installerName(version)}`;
  await writeManifest(join(root, directory), version, notesFile);
  const bridge = version === bridgeVersion;
  if (bridge) await writeManifest(join(root, directory), version, notesFile, bridgeReleases, join(root, directory, 'bridge', 'latest.json'));
  const local = await checkBundle(join(root, directory), version, pubkey);
  console.log(`${installer} passed the updater check.\n${describe(local)}`);
  if (bridge) {
    const written = JSON.parse(await readFile(join(root, directory, 'bridge', 'latest.json'), 'utf8'));
    const entry = checkManifest(written, version, bridgeReleases);
    if (entry.signature !== (await readFile(join(root, `${installer}.sig`), 'utf8')).trim()) {
      throw new Error('bridge/latest.json\'s signature differs from the installer\'s .sig file.');
    }
    console.log(`The bridge latest.json for v1.0.0 points to ${entry.url}.`);
  }
  if (signing) {
    const files = [
      join(root, installer),
      join(tauriDir, 'target', 'release', 'progravity.exe'),
      join(tauriDir, 'target', 'release', 'progravity-cli.exe'),
    ];
    console.log(`Authenticode: ${checkAuthenticode(authenticode(root, files), signing.thumbprint)} files validly signed and timestamped.`);
  }

  const createRelease = ['release', 'create', `v${version}`, installer, `${installer}.sig`, `${directory}/latest.json`,
    '--repo', `github.com/${repository}`, '--latest', '--notes-file', notesFile];
  const createBridge = ['release', 'create', `v${version}`, installer, `${installer}.sig`, `${directory}/bridge/latest.json`,
    '--repo', `github.com/${bridgeRepository}`, '--latest', '--notes-file', notesFile];
  if (!publish && !built) {
    console.log(`Test this installer. Then node scripts/publish-public.mjs <checkout> --push makes the "Progravity ${version}" snapshot, and this publishes exactly the installer you tested:`);
    console.log(`node scripts/release.mjs <release-notes-file> --publish-built ${local.sha256}${requireSigning ? ' --require-signing' : ''}`);
    return;
  }
  publishRelease(root, git, version, createRelease);
  if (bridge) execFileSync('gh', createBridge, { cwd: root, env: ghEnv(), stdio: 'inherit' });
  const checks = [[endpoint, undefined, '--remote']];
  if (bridge) checks.push([bridgeEndpoint, bridgeReleases, '--bridge']);
  for (const [address, base, flag] of checks) {
    try {
      const remote = await checkRemote(address, pubkey, version, fetch, base);
      if (remote.sha256 !== local.sha256) throw new Error('The published installer differs from the local build.');
      console.log(`The published release passed the updater check at ${address}.`);
    } catch (error) {
      throw new Error(`Published, but the updater check at ${address} failed: ${error.message}\n` +
        `Retry in a few minutes with: node scripts/updater-check.mjs ${flag} --expect ${version}`);
    }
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
