import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { link, mkdir, mkdtemp, readdir, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import { createHash, generateKeyPairSync, randomBytes, sign as cryptoSign } from 'node:crypto';
import { bridgeVersion, buildManifest, writeManifest } from './release-manifest.mjs';
import { checkAuthenticode, checkChangelog, dryRun, parseArgs, preflight, releaseVersion, signingConfig, snapshotCommit } from './release.mjs';
import {
  bridgeEndpoint, bridgeReleases, checkBundle, checkInstaller, checkManifest, checkRemote, installerName, manifestEndpoint, parsePublicKey,
  readConfig, releases, report, runChecks, updaterChecks, verifySignature,
} from './updater-check.mjs';
import { backupKey, checkKey } from './updater-key.mjs';

test('release preflight accepts CRLF and paths with spaces, and refuses unsafe inputs', async t => {
  const root = await mkdtemp(join(tmpdir(), 'progravity release '));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, 'src-tauri'));
  const cargo = join(root, 'src-tauri', 'Cargo.toml');
  const notes = join(root, 'release notes.md');
  const key = join(root, 'test.key');
  await writeFile(join(root, 'src-tauri', 'tauri.conf.json'), '{"version":"1.2.3"}');
  await writeFile(join(root, 'package.json'), '{"version":"1.2.3"}');
  await writeFile(cargo, '[package] # metadata\r\n# [release]\r\nversion = "1.2.3" # release\r\n[dependencies]\r\n');
  await writeFile(notes, 'Release notes.\r\n');
  await writeFile(key, 'placeholder');
  await writeFile(join(root, 'CHANGELOG.md'), '# Changelog\r\n\r\n## 1.2.3\r\n\r\n- A change.\r\n');

  let status = '';
  let branches = '  origin/HEAD -> origin/main\r\n  origin/main\r\n';
  const git = command => ({ status, branch: branches })[command];
  const check = () => preflight(root, notes, key, git);
  assert.equal(await check(), '1.2.3');

  status = '?? untracked.txt\r\n';
  await assert.rejects(check(), /worktree changes/);
  status = '';
  const origin = branches;
  branches = '  origin/HEAD -> origin/main\r\n  upstream/main\r\n';
  await assert.rejects(check(), /must be on an origin branch/);
  branches = origin;

  await writeFile(cargo, '[package]\r\nversion = "1.2.4"\r\n[dependencies]\r\nversion = "1.2.3"\r\n');
  await assert.rejects(check(), /versions must match/);
  await writeFile(cargo, '[package]\r\nversion = "1.2.3"\r\n');
  await mkdir(join(root, 'ui'));
  await writeFile(join(root, 'ui', 'package.json'), '{"version":"1.2.4"}');
  await assert.rejects(check(), /versions must match/);
  await writeFile(join(root, 'ui', 'package.json'), '{"name":"ui"}');
  assert.deepEqual(await releaseVersion(root), { version: '1.2.3', ui: false });

  await writeFile(join(root, 'CHANGELOG.md'), '# Changelog\r\n\r\n## 1.2.2\r\n\r\n- Older.\r\n');
  await assert.rejects(check(), /no "## 1.2.3" section/);
  await rm(join(root, 'CHANGELOG.md'));
  await assert.rejects(check(), /no CHANGELOG.md/);
  await writeFile(join(root, 'CHANGELOG.md'), '## 1.2.3\r\n\r\n- A change.\r\n');

  await writeFile(notes, ' \r\n');
  await assert.rejects(check(), /non-empty release notes/);
  await rm(notes);
  await assert.rejects(check(), /non-empty release notes/);
  await link(key, notes);
  await assert.rejects(check(), /cannot be the updater key/);
  await rm(notes);
  await writeFile(notes, 'Release notes.\r\n');
  await rm(key);
  await assert.rejects(check(), /signing key file is missing/);
});

test('release manifest requires the installer signature and describes the versioned NSIS asset', async t => {
  const directory = await mkdtemp(join(tmpdir(), 'progravity-manifest-'));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const version = '1.2.3';
  const installer = join(directory, 'Progravity_1.2.3_x64-setup.exe');
  const notesFile = join(directory, 'release-notes.md');
  const output = join(directory, 'latest.json');
  await writeFile(installer, 'fake installer');
  await writeFile(notesFile, 'New feature.\n\nFixed a bug.\n');
  await assert.rejects(writeManifest(directory, version, notesFile), { code: 'ENOENT' });
  await assert.rejects(readFile(output), { code: 'ENOENT' });
  await writeFile(`${installer}.sig`, 'fake signature\n');
  // The notes are published, so the updater key is refused as notes here too (not only in release.mjs).
  const keyFile = join(directory, 'progravity-updater.key');
  await writeFile(keyFile, 'stand-in key\n');
  await assert.rejects(writeManifest(directory, version, keyFile, undefined, undefined, keyFile), /cannot be the updater key/);
  await assert.rejects(readFile(output), { code: 'ENOENT' });
  assert.equal(await writeManifest(directory, version, notesFile), output);
  const { pub_date, ...manifest } = JSON.parse(await readFile(output, 'utf8'));
  assert.equal(new Date(pub_date).toISOString(), pub_date);
  assert.deepEqual(manifest, {
    version,
    notes: 'New feature.\n\nFixed a bug.',
    platforms: {
      'windows-x86_64': {
        signature: 'fake signature',
        url: 'https://github.com/maliktafheem/progravity/releases/download/v1.2.3/Progravity_1.2.3_x64-setup.exe',
      },
    },
  });
});

// A minisign signer for tests only: an Ed25519 key made per run, never a real updater key.
function testKey() {
  const { privateKey, publicKey } = generateKeyPairSync('ed25519');
  const id = randomBytes(8);
  const x = Buffer.from(publicKey.export({ format: 'jwk' }).x, 'base64url');
  const box = (comment, line) => Buffer.from(`untrusted comment: ${comment}\n${line}\n`).toString('base64');
  const pubkey = box('minisign public key', Buffer.concat([Buffer.from('Ed'), id, x]).toString('base64'));
  const sign = (data, trusted, prehash = true) => {
    const message = prehash ? createHash('blake2b512').update(data).digest() : data;
    const signature = cryptoSign(null, message, privateKey);
    const global = cryptoSign(null, Buffer.concat([signature, Buffer.from(trusted)]), privateKey);
    return Buffer.from(['untrusted comment: signature from tauri secret key',
      Buffer.concat([Buffer.from(prehash ? 'ED' : 'Ed'), id, signature]).toString('base64'),
      `trusted comment: ${trusted}`, global.toString('base64'), ''].join('\n')).toString('base64');
  };
  return { pubkey, sign, keyId: Buffer.from(id).reverse().toString('hex').toUpperCase() };
}

const trustedFor = (version, file = `Progravity_${version}_x64-setup.exe`) =>
  `timestamp:1796980740\tfile:${file}\tversion:${version}`;

test('updater signature check matches Tauri minisign and refuses tampering', () => {
  const { pubkey, sign, keyId } = testKey();
  const data = Buffer.from('installer bytes');
  for (const prehash of [true, false]) {
    const result = verifySignature(data, sign(data, trustedFor('1.2.3'), prehash), pubkey);
    assert.equal(result.keyId, keyId);
    assert.equal(result.prehashed, prehash);
    assert.deepEqual(result.fields, { timestamp: '1796980740', file: 'Progravity_1.2.3_x64-setup.exe', version: '1.2.3' });
  }
  const signature = sign(data, trustedFor('1.2.3'));
  assert.throws(() => verifySignature(Buffer.from('installer bytez'), signature, pubkey), /does not match this installer/);
  assert.throws(() => verifySignature(data, signature, testKey().pubkey), /but the app trusts key/);
  const lines = Buffer.from(signature, 'base64').toString().split('\n');
  lines[2] = `trusted comment: ${trustedFor('9.9.9')}`;
  assert.throws(() => verifySignature(data, Buffer.from(lines.join('\n')).toString('base64'), pubkey), /trusted comment was changed/);
  assert.throws(() => verifySignature(data, '', pubkey), /signature is empty/);
  assert.throws(() => verifySignature(data, Buffer.from('nope').toString('base64'), pubkey), /not a minisign signature/);
  assert.throws(() => parsePublicKey(''), /public key is missing/);
  // The real key ID shown in the app's own public key comment.
  const appKey = JSON.parse(readFileSync(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8')).plugins.updater.pubkey;
  assert.equal(parsePublicKey(appKey).keyId, Buffer.from(appKey, 'base64').toString().match(/public key: (\w+)/)[1]);
});

test('updater check accepts only the manifest and installer the app would install', async t => {
  const { pubkey, sign } = testKey();
  const directory = await mkdtemp(join(tmpdir(), 'progravity updater '));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const version = '1.2.3';
  const installer = join(directory, installerName(version));
  const notesFile = join(directory, 'notes.md');
  const data = Buffer.from('fake installer');
  await writeFile(installer, data);
  await writeFile(notesFile, 'Notes.\n');
  await writeFile(`${installer}.sig`, sign(data, trustedFor(version)));
  await writeManifest(directory, version, notesFile);
  const result = await checkBundle(directory, version, pubkey);
  assert.equal(result.size, data.length);
  assert.equal(result.sha256, createHash('sha256').update(data).digest('hex'));
  await assert.rejects(checkBundle(directory, '1.2.4', pubkey), { code: 'ENOENT' });

  const manifest = JSON.parse(await readFile(join(directory, 'latest.json'), 'utf8'));
  const entry = manifest.platforms['windows-x86_64'];
  const variant = change => {
    const copy = structuredClone(manifest);
    change(copy, copy.platforms['windows-x86_64']);
    return copy;
  };
  assert.throws(() => checkManifest(manifest, '1.2.4'), /announces 1.2.3, expected 1.2.4/);
  assert.throws(() => checkManifest(variant(m => { m.notes = ' '; }), version), /no release notes/);
  assert.throws(() => checkManifest(variant(m => { m.pub_date = 'soon'; }), version), /pub_date/);
  assert.throws(() => checkManifest(variant(m => { m.platforms['darwin-aarch64'] = entry; }), version), /exactly one platform/);
  assert.throws(() => checkManifest(variant((m, e) => { e.url = e.url.replace('https', 'http'); }), version), /only downloads/);
  assert.throws(() => checkManifest(variant((m, e) => { e.url = e.url.replace('/progravity/', '/other/'); }), version), /only downloads/);
  // v1.0.0 downloads only from the old releases repository: the bridge copy must point there, and only there.
  const bridged = buildManifest(version, 'Notes.', entry.signature, new Date(), bridgeReleases);
  assert.throws(() => checkManifest(bridged, version), /only downloads/);
  assert.equal(checkManifest(bridged, version, bridgeReleases).url,
    `https://github.com/maliktafheem/progravity-releases/releases/download/v${version}/${installerName(version)}`);
  assert.throws(() => checkManifest(manifest, version, bridgeReleases), /only downloads/);

  await writeFile(`${installer}.sig`, sign(data, trustedFor(version).replace('1796980740', '1796980741')));
  await assert.rejects(checkBundle(directory, version, pubkey), /differs from the installer's .sig/);
  for (const [trusted, error] of [[trustedFor('1.2.2'), /bound to version 1.2.2/],
    ['timestamp:1796980740', /carries no version/], [trustedFor(version, 'other.exe'), /made for other.exe/]]) {
    assert.throws(() => checkInstaller(data, { ...entry, version, signature: sign(data, trusted) }, pubkey), error);
  }

  const good = { ...entry, signature: sign(data, trustedFor(version)) };
  const published = { ...manifest, platforms: { 'windows-x86_64': good } };
  const requests = [];
  const fetchFake = (bodies, status = 200) => async url => {
    requests.push(url);
    return { ok: status === 200, status, url, arrayBuffer: async () => bodies[url] };
  };
  const endpoint = manifestEndpoint;
  const bodies = { [endpoint]: Buffer.from(JSON.stringify(published)), [entry.url]: data };
  assert.equal((await checkRemote(endpoint, pubkey, version, fetchFake(bodies))).version, version);
  assert.deepEqual(requests, [endpoint, entry.url]);
  await assert.rejects(checkRemote(endpoint, pubkey, '1.2.4', fetchFake(bodies)), /expected 1.2.4/);
  await assert.rejects(checkRemote(endpoint, pubkey, version, fetchFake({ ...bodies, [entry.url]: Buffer.from('other') })),
    /does not match this installer/);
  await assert.rejects(checkRemote(endpoint, pubkey, version, fetchFake(bodies, 404)), /HTTP 404/);
  await assert.rejects(checkRemote(endpoint.replace('https', 'http'), pubkey, version, fetchFake(bodies)), /non-HTTPS/);
});

test('updater key check and backup never touch a real key and refuse unsafe places', async t => {
  const root = await mkdtemp(join(tmpdir(), 'progravity key '));
  t.after(() => rm(root, { recursive: true, force: true }));
  const { pubkey, sign } = testKey();
  const other = testKey();
  const keyFile = join(root, 'home', '.tauri', 'progravity-updater.key');
  const usb = join(root, 'usb drive');
  await mkdir(join(root, 'home', '.tauri'), { recursive: true });
  await mkdir(join(root, 'repo'));
  await mkdir(usb);
  await writeFile(keyFile, 'test key contents');
  // Stands in for `tauri signer sign`: signs with the test key that this key file represents.
  const signWith = signer => async (key, file, version) => {
    assert.equal(await readFile(key, 'utf8'), 'test key contents');
    await writeFile(`${file}.sig`, signer.sign(await readFile(file), trustedFor(version, 'key-check.bin')));
  };
  const options = { root: join(root, 'repo'), home: join(root, 'home'), pubkey, sign: signWith({ sign }) };
  assert.match(await checkKey(keyFile, pubkey, options.sign), /^[0-9A-F]{16}$/);
  await assert.rejects(checkKey(keyFile, pubkey, signWith(other)), /but the app trusts key/);
  await assert.rejects(checkKey(join(root, 'missing.key'), pubkey, options.sign), /No updater key/);
  await assert.rejects(checkKey(keyFile, pubkey, () => { throw Object.assign(new Error(), { stderr: 'bad password\n' }); }),
    /could not sign with .*: bad password/);

  await assert.rejects(backupKey(keyFile, join(root, 'repo'), options), /inside the repository/);
  await assert.rejects(backupKey(keyFile, join(root, 'home', 'OneDrive'), options), /not in your user profile/);
  await assert.rejects(backupKey(keyFile, join(root, 'no drive'), options), /is not a folder/);
  await assert.rejects(backupKey(keyFile, usb, { ...options, sign: signWith(other) }), /but the app trusts key/);
  await assert.rejects(readFile(join(usb, 'progravity-updater.key')), { code: 'ENOENT' });
  const { destination } = await backupKey(keyFile, usb, options);
  assert.equal(await readFile(destination, 'utf8'), 'test key contents');
  await assert.rejects(backupKey(keyFile, usb, options), /already exists/);
});

test('release dry run makes every check, stops at none, and writes, builds or publishes nothing', async t => {
  const root = await mkdtemp(join(tmpdir(), 'progravity dry run '));
  t.after(() => rm(root, { recursive: true, force: true }));
  const signer = testKey();
  const bundleDirectory = join(root, 'src-tauri', 'target', 'release', 'bundle', 'nsis');
  const notesFile = join(root, 'notes.md');
  const keyFile = join(root, 'home', 'progravity-updater.key');
  const config = {
    version: '1.2.3',
    plugins: { updater: { pubkey: signer.pubkey, endpoints: [manifestEndpoint], requireSignedVersion: true } },
  };
  const writeConfig = () => writeFile(join(root, 'src-tauri', 'tauri.conf.json'), JSON.stringify(config));
  await mkdir(bundleDirectory, { recursive: true });
  await mkdir(join(root, 'ui'));
  await mkdir(join(root, 'home'));
  await writeConfig();
  await writeFile(join(root, 'src-tauri', 'Cargo.toml'), '[package]\nversion = "1.2.3"\n');
  await writeFile(join(root, 'package.json'), '{"version":"1.2.3"}');
  await writeFile(join(root, 'ui', 'package.json'), '{"name":"progravity-ui"}');
  await writeFile(join(root, 'CHANGELOG.md'), '# Changelog\n\n## 1.2.3 (2026-12-13)\n\n- First change.\n- Second change.\n');
  await writeFile(notesFile, 'Release notes.\n');
  await writeFile(keyFile, 'test key contents');
  let status = '';
  const git = command => ({ status, branch: '  origin/master\n' })[command];
  const signed = [];
  const sign = async (key, file, version) => {
    signed.push(version);
    await writeFile(`${file}.sig`, signer.sign(await readFile(file), trustedFor(version, 'key-check.bin')));
  };
  const options = { notesFile, keyFile, git, env: {}, platform: 'linux', requireSigning: false, sign, bundleDirectory };
  const files = async () => (await readdir(root, { recursive: true })).sort();
  const before = await files();
  const run = async (changes = {}) => Object.fromEntries((await dryRun(root, { ...options, ...changes }))
    .map(({ name, status, detail }) => [name, `${status}: ${detail}`]));

  const passed = await run();
  assert.deepEqual(Object.keys(passed), ['worktree is clean', 'HEAD is on an origin branch', 'versions agree',
    'changelog has the version', 'release notes file', 'Windows code signing', 'updater public key', 'updater address',
    'updater manifest shape', 'bridge for v1.0.0', 'local bundle signature', 'updater key matches the app']);
  assert.match(passed['bridge for v1.0.0'], /^skip: only 1\.0\.1 is also published to maliktafheem\/progravity-releases$/);
  assert.match(passed['versions agree'], /^ok: 1\.2\.3 .*ui\/package\.json has no version/);
  assert.equal(passed['changelog has the version'], 'ok: 2 entries under 1.2.3');
  assert.match(passed['Windows code signing'], /^ok: off/);
  assert.equal(passed['updater public key'], `ok: minisign key ${signer.keyId}`);
  assert.match(passed['updater manifest shape'], /^ok: .*\/v1\.2\.3\/Progravity_1\.2\.3_x64-setup\.exe$/);
  assert.match(passed['local bundle signature'], /^skip: no Progravity_1\.2\.3_x64-setup\.exe built yet/);
  assert.equal(passed['updater key matches the app'], `ok: signed a throwaway file with key ${signer.keyId}`);
  assert.deepEqual(signed, ['0.0.0']);
  assert.deepEqual(await files(), before);
  assert.match(report(await dryRun(root, options)), /\nAll 10 checks passed, 2 skipped\.$/);

  // Every failure is reported in the same run, and the other checks still run.
  status = ' M src-tauri/src/main.rs\n';
  await writeFile(join(root, 'ui', 'package.json'), '{"version":"1.2.4"}');
  await writeFile(join(root, 'CHANGELOG.md'), '# Changelog\n\n## 1.2.2\n\n- Older.\n');
  await writeFile(notesFile, '\n');
  config.plugins.updater.endpoints = [manifestEndpoint.replace('https', 'http')];
  await writeConfig();
  await rm(keyFile);
  const env = { PROGRAVITY_SIGN_THUMBPRINT: 'a'.repeat(40), PROGRAVITY_SIGN_TIMESTAMP_URL: 'http://timestamp.example' };
  const failed = await run({ env });
  assert.match(failed['worktree is clean'], /^fail: Commit or move/);
  assert.match(failed['HEAD is on an origin branch'], /^ok/);
  assert.match(failed['versions agree'], /^fail: .*must match/);
  assert.match(failed['changelog has the version'], /^fail: .*no "## 1\.2\.3" section/);
  assert.match(failed['release notes file'], /^fail: .*non-empty release notes/);
  assert.match(failed['Windows code signing'], /^fail: .*only on Windows/);
  assert.match(failed['updater public key'], /^ok/);
  assert.match(failed['updater address'], /^fail: .*exactly one updater endpoint/);
  assert.match(failed['updater manifest shape'], /^skip: no release notes/);
  assert.match(failed['updater key matches the app'], /^fail: .*key file is missing/);
  assert.match(report(await dryRun(root, { ...options, env })), /\n7 of 12 checks failed\.$/);
  assert.match((await run({ requireSigning: true }))['Windows code signing'], /^fail: --require-signing/);
  assert.match((await run({ env, platform: 'win32' }))['Windows code signing'], /^ok: on, certificate A{40}$/);

  // A built bundle is checked as the in-app updater would check it.
  status = '';
  await writeFile(join(root, 'ui', 'package.json'), '{"version":"1.2.3"}');
  await writeFile(join(root, 'CHANGELOG.md'), '## v1.2.3\n\n- First change.\n');
  await writeFile(notesFile, 'Release notes.\n');
  config.plugins.updater.endpoints = [manifestEndpoint];
  config.plugins.updater.requireSignedVersion = false;
  await writeConfig();
  await writeFile(keyFile, 'test key contents');
  const installer = join(bundleDirectory, installerName('1.2.3'));
  await writeFile(installer, 'fake installer');
  await writeFile(`${installer}.sig`, signer.sign(Buffer.from('fake installer'), trustedFor('1.2.3')));
  await writeManifest(bundleDirectory, '1.2.3', notesFile);
  const built = await run();
  assert.match(built['versions agree'], /and ui\/package\.json$/);
  assert.match(built['updater address'], /^fail: .*requireSignedVersion/);
  assert.match(built['local bundle signature'], new RegExp(`^ok: Signed by updater key ${signer.keyId} .*version 1\\.2\\.3\\.; 14 bytes`));
  await writeFile(installer, 'other installer');
  assert.match((await run())['local bundle signature'], /^fail: .*does not match this installer/);
});

test('the updater dry run passes on the app\'s own config, and the checks report without stopping', async t => {
  const empty = await mkdtemp(join(tmpdir(), 'progravity no bundle '));
  t.after(() => rm(empty, { recursive: true, force: true }));
  const config = await readConfig(fileURLToPath(new URL('../', import.meta.url)));
  const results = await runChecks(updaterChecks(config, config.version, 'Notes.', empty));
  assert.deepEqual(results.map(result => result.status), ['ok', 'ok', 'ok', config.version === bridgeVersion ? 'ok' : 'skip', 'skip']);
  assert.match(results[0].detail, /^minisign key [0-9A-F]{16}$/);
  assert.equal(results[1].detail, 'https://github.com/maliktafheem/progravity/releases/latest/download/latest.json, signed version required');
  const bridge = await runChecks(updaterChecks(config, bridgeVersion, 'Notes.', empty));
  assert.equal(bridge[3].detail, 'also published to maliktafheem/progravity-releases; its latest.json points to ' +
    `https://github.com/maliktafheem/progravity-releases/releases/download/v${bridgeVersion}/${installerName(bridgeVersion)}`);
  assert.equal(bridgeEndpoint, 'https://github.com/maliktafheem/progravity-releases/releases/latest/download/latest.json');

  const mixed = await runChecks([['a', () => 'fine'], ['b', () => { throw new Error('broken'); }], ['c', async () => ({ skip: 'later' })],
    ['d', () => undefined]]);
  assert.deepEqual(mixed, [{ name: 'a', status: 'ok', detail: 'fine' }, { name: 'b', status: 'fail', detail: 'broken' },
    { name: 'c', status: 'skip', detail: 'later' }, { name: 'd', status: 'ok', detail: '' }]);
  assert.equal(report(mixed), 'ok    a: fine\nFAIL  b: broken\nskip  c: later\nok    d\n1 of 4 checks failed.');
  assert.deepEqual(buildManifest('1.2.3', ' Notes.\n', 'sig', new Date(0)), {
    version: '1.2.3', notes: 'Notes.', pub_date: '1970-01-01T00:00:00.000Z',
    platforms: { 'windows-x86_64': { signature: 'sig', url: `https://github.com/maliktafheem/progravity/releases/download/v1.2.3/${installerName('1.2.3')}` } },
  });
  assert.equal(releases, 'https://github.com/maliktafheem/progravity/releases/download');
  await assert.rejects(checkChangelog(empty, '1.2.3'), /no CHANGELOG.md/);
});

test('a release is tagged only on the public repository\'s snapshot of that version', () => {
  const repo = { full_name: 'maliktafheem/progravity', visibility: 'public' };
  const main = { sha: 'abc123', commit: { message: 'Progravity 1.0.1' } };
  assert.equal(snapshotCommit(repo, main, '1.0.1'), 'abc123');
  assert.throws(() => snapshotCommit(repo, main, '1.0.2'), /not the snapshot "Progravity 1\.0\.2".*publish-public/);
  assert.throws(() => snapshotCommit({ ...repo, visibility: 'private' }, main, '1.0.1'), /public repository/);
  assert.throws(() => snapshotCommit({ ...repo, full_name: 'maliktafheem/progravity-releases' }, main, '1.0.1'), /public repository/);
  assert.throws(() => snapshotCommit(repo, { sha: 'abc123', commit: { message: 'Progravity 1.0.1\n\nextra' } }, '1.0.1'), /not the snapshot/);
});

test('release signing settings are opt-in, validated, and never carry secrets', () => {
  assert.equal(signingConfig({}), null);
  const thumbprint = '0123456789abcdef0123456789abcdef01234567';
  assert.deepEqual(signingConfig({
    PROGRAVITY_SIGN_THUMBPRINT: '01 23 45 67 89 ab cd ef 01 23 45 67 89 ab cd ef 01 23 45 67',
    PROGRAVITY_SIGN_TIMESTAMP_URL: 'http://timestamp.example.com',
  }), {
    thumbprint: thumbprint.toUpperCase(),
    config: { bundle: { windows: { certificateThumbprint: thumbprint.toUpperCase(), digestAlgorithm: 'sha256',
      timestampUrl: 'http://timestamp.example.com/', tsp: true } } },
  });
  assert.throws(() => signingConfig({ PROGRAVITY_SIGN_THUMBPRINT: thumbprint }), /TIMESTAMP_URL/);
  assert.throws(() => signingConfig({ PROGRAVITY_SIGN_THUMBPRINT: 'abc', PROGRAVITY_SIGN_TIMESTAMP_URL: 'http://t' }), /40-character/);
  assert.throws(() => signingConfig({ PROGRAVITY_SIGN_THUMBPRINT: thumbprint, PROGRAVITY_SIGN_TIMESTAMP_URL: 'file:///t' }), /TIMESTAMP_URL/);
  assert.throws(() => signingConfig({ PROGRAVITY_SIGN_TIMESTAMP_URL: 'http://t' }), /without PROGRAVITY_SIGN_THUMBPRINT/);
  const command = ['trusted-signing-cli', '-e', 'https://eus.codesigning.azure.net', '-a', 'account', '-c', 'profile', '%1'];
  assert.deepEqual(signingConfig({ PROGRAVITY_SIGN_COMMAND: JSON.stringify(command) }), {
    thumbprint: null, config: { bundle: { windows: { signCommand: { cmd: command[0], args: command.slice(1) } } } },
  });
  for (const value of ['trusted-signing-cli %1', '["tool"]', '["tool", "file"]', '["%1", "x"]', '["tool", ""]']) {
    assert.throws(() => signingConfig({ PROGRAVITY_SIGN_COMMAND: value }), /JSON array/);
  }
  assert.throws(() => signingConfig({ PROGRAVITY_SIGN_COMMAND: JSON.stringify(command), PROGRAVITY_SIGN_THUMBPRINT: thumbprint }), /not both/);

  const ok = { Path: 'a.exe', Status: 'Valid', Thumbprint: thumbprint, Timestamped: true };
  assert.equal(checkAuthenticode(ok, thumbprint.toUpperCase()), 1);
  assert.equal(checkAuthenticode([ok, { ...ok, Path: 'b.exe' }], null), 2);
  assert.throws(() => checkAuthenticode([ok, { ...ok, Status: 'NotSigned' }], null), /not validly code signed \(NotSigned\)/);
  assert.throws(() => checkAuthenticode({ ...ok, Timestamped: false }, null), /no timestamp/);
  assert.throws(() => checkAuthenticode({ ...ok, Thumbprint: 'FFFF' }, thumbprint.toUpperCase()), /signed by certificate FFFF/);
  assert.throws(() => checkAuthenticode([], null), /No Authenticode/);

  assert.deepEqual(parseArgs(['notes.md']), { notes: 'notes.md', publish: false, requireSigning: false, dryRun: false });
  assert.deepEqual(parseArgs(['notes.md', '--require-signing', '--publish']),
    { notes: 'notes.md', publish: true, requireSigning: true, dryRun: false });
  assert.deepEqual(parseArgs(['notes.md', '--dry-run', '--require-signing']),
    { notes: 'notes.md', publish: false, requireSigning: true, dryRun: true });
  for (const args of [[], ['--publish'], ['--dry-run'], ['notes.md', '--publish', '--publish'], ['notes.md', '--sign'],
    ['notes.md', '--dry-run', '--publish']]) {
    assert.throws(() => parseArgs(args), /Usage/);
  }
});

// Offline checks of the engine step script and the smoke script. The UI has its own tests (ui/, npm test).

const source = path => readFileSync(new URL(path, import.meta.url), 'utf8');
const smoke = () => source('./smoke.mjs').replace(/^import .*;$/gm, '');

test('second-chat smoke fails on a whole Gemini error or empty reply', async () => {
  const geminiFailures = JSON.parse(source('../src-tauri/src/gemini-failures.json'));
  const p = s => ({ t: 'p', c: [{ s }] });
  // Stricter than the core: a short answer in the same words fails a test run too, so a new
  // wording of Gemini's error never counts as a pass. A long answer or a quote does not.
  const long = 'The install finished. ' + 'Each package was checked and linked. '.repeat(6) + 'Nothing went wrong.';
  for (const [blocks, code] of [[[], 1], [[p(geminiFailures[3])], 1],
    [[p('Something went wrong during install. Try again.')], 1], [[p(long)], 0],
    [[{ t: 'quote', c: [{ s: geminiFailures[0] }] }], 0]]) {
    const process = { argv: ['node', 'smoke', 'second', 'hello', 'ask'], env: {}, exitCode: 0 };
    const replies = [{ chat: 'c' }, { messages: [{ role: 'gemini', blocks }] }];
    const run = vm.runInNewContext('(async () => {' + smoke() + '})', { process, geminiFailures, console: { log() {} },
      fetch: async () => ({ json: async () => [{ type: 'page', url: 'tauri://localhost/' }] }),
      WebSocket: class {
        constructor() { queueMicrotask(() => this.onopen()); }
        send(raw) { this.onmessage({ data: JSON.stringify({ id: JSON.parse(raw).id, result: { result: { value: replies.shift() } } }) }); }
        close() {}
      },
    });
    await run();
    assert.equal(process.exitCode, code);
  }
});

test('hollow.js bootstrap decodes escaped WIZ tokens >1024 chars and keeps all secrets in-page', async () => {
  const longToken = 'A'.repeat(1206) + '==';
  const html = `{"d2zJAe":"AIzaSyTestKey1234567890123456789012345","SNlM0e":"xsrf:123","qKIAYe":"push1","Ylro7b":"pctx1","PI9WOb":"${'A'.repeat(1206)}\\u003d\\u003d","cfb2h":"boq_gemini-web-uiserver_20261207.01_p0","FdrFJe":"-12345"}`;
  const win = {
    default_BardChatUi: {
      // Dynamic discovery test (non-hardcoded minified name)
      xYz() {
        const isDisposed = () => false;
        if (!win._mgr || isDisposed()) win._mgr = new (function Mgr() {
          this.snapshot = async () => '!mock_bg_token';
          this.pause = () => {};
        })();
        return win._mgr;
      },
    },
  };
  const step = vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    window: win,
    location: { origin: 'https://gemini.google.com', pathname: '/app' },
    document: { cookie: 'SAPISID=secret_sapisid' },
    crypto: globalThis.crypto,
    URL,
    URLSearchParams,
    TextEncoder,
    TextDecoder,
    AbortController,
    btoa,
    atob,
    setTimeout,
    clearTimeout,
    fetch: async url => {
      if (url === '/app') return { ok: true, status: 200, url: 'https://gemini.google.com/app', text: async () => html };
      throw new Error('unexpected fetch: ' + url);
    },
  });
  const boot = await step('bootstrap', {});
  assert.equal(boot.status, 200);
  assert.equal(boot.hasApiKey, true);
  assert.equal(boot.hasServerToken, true);
  assert.equal(boot.hasSapisid, true);
  assert.equal(boot.setupNeeded, false);
  assert.equal(win.__pgHollow.tokens.PI9WOb, longToken);
  const serialized = JSON.stringify(boot);
  for (const secret of ['AIzaSyTestKey', 'xsrf:123', 'secret_sapisid', 'AAAAAA']) {
    assert.equal(serialized.includes(secret), false, `leaked ${secret}`);
  }
});

test('hollow.js bootstraps again from a fresh /app when its page loaded signed out', async () => {
  // Fresh-user test 2026-12-13: the host page loaded before sign-in had the API key but no
  // SNlM0e, ping said bootstrapped, and every batchexecute failed with bootstrap_required.
  let fetched = 0;
  const step = vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    window: { WIZ_global_data: { d2zJAe: 'AIzaSyTestKey1234567890123456789012345', cfb2h: 'boq_test' } },
    location: { origin: 'https://gemini.google.com', pathname: '/app' },
    document: { cookie: '' },
    crypto: globalThis.crypto, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, btoa, atob,
    setTimeout, clearTimeout,
    fetch: async url => {
      if (url !== '/app') throw new Error('unexpected fetch: ' + url);
      fetched++;
      return { ok: true, status: 200, url: 'https://gemini.google.com/app',
        text: async () => '{"d2zJAe":"AIzaSyTestKey1234567890123456789012345","SNlM0e":"xsrf:1","PI9WOb":"srv"}' };
    },
  });
  assert.equal((await step('ping', {})).bootstrapped, false);
  const boot = await step('bootstrap', {});
  assert.equal(fetched, 1, 'the stale signed-out page data is not reused');
  assert.equal(boot.hasSnlm0e, true);
  assert.equal((await step('ping', {})).bootstrapped, true);
});

test('hollow.js bootstrap reports setupNeeded, as a boolean only, for an account that never opened Gemini', async () => {
  // Signed in (SAPISID) and not sent to sign-in, but /app has no SNlM0e: Gemini's welcome,
  // terms or age page is in the way. The result carries no page text, URL or token.
  const welcome = '<html><title>Welcome to Gemini</title>{"d2zJAe":"AIzaSyTestKey1234567890123456789012345","cfb2h":"boq_test"} I agree</html>';
  const fetched = [];
  const context = (cookie, url, html, status = 200) => ({
    window: {},
    location: { origin: 'https://gemini.google.com', pathname: '/app' },
    document: { cookie },
    crypto: globalThis.crypto, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, btoa, atob,
    setTimeout, clearTimeout,
    fetch: async u => {
      fetched.push(u);
      if (u !== '/app') throw new Error('unexpected fetch: ' + u);
      return { ok: status === 200, status, url, text: async () => html };
    },
  });
  const step = vm.runInNewContext(source('../src-tauri/src/hollow.js'),
    context('SAPISID=secret_sapisid', 'https://gemini.google.com/app?welcome=secret_path', welcome));
  const boot = await step('bootstrap', {});
  assert.equal(boot.setupNeeded, true);
  assert.equal(boot.hasSnlm0e, false);
  assert.equal(boot.redirectedToSignIn, false);
  for (const [key, value] of Object.entries(boot)) {
    if (key === 'buildLabel' || key === 'bgStage') continue;
    assert.ok(typeof value === 'boolean' || typeof value === 'number', `${key} is not a plain flag or count`);
  }
  const serialized = JSON.stringify(boot);
  for (const secret of ['AIzaSyTestKey', 'secret_sapisid', 'secret_path', 'Welcome', 'I agree']) {
    assert.equal(serialized.includes(secret), false, `leaked ${secret}`);
  }
  // The first-use wait bootstraps every few seconds: no robot check (Waa/Create) without SNlM0e.
  assert.deepEqual(fetched, ['/app']);
  assert.equal(boot.bgStage, 'skipped');
  // A server error page lacks SNlM0e too, but it is not Gemini's welcome page.
  const failing = vm.runInNewContext(source('../src-tauri/src/hollow.js'),
    context('SAPISID=secret_sapisid', 'https://gemini.google.com/app', '<html>Server Error</html>', 500));
  assert.equal((await failing('bootstrap', {})).setupNeeded, false);

  // Failure cases: signed out, or sent to sign-in, is a sign-in problem, not a setup one.
  const signedOut = vm.runInNewContext(source('../src-tauri/src/hollow.js'),
    context('', 'https://gemini.google.com/app', welcome));
  assert.equal((await signedOut('bootstrap', {})).setupNeeded, false);
  const redirected = vm.runInNewContext(source('../src-tauri/src/hollow.js'),
    context('SAPISID=secret_sapisid', 'https://accounts.google.com/ServiceLogin', '<html></html>'));
  const sent = await redirected('bootstrap', {});
  assert.equal(sent.redirectedToSignIn, true);
  assert.equal(sent.setupNeeded, false);
});

test('hollow.js enforces narrow allowlists for batchexecute, delete_failed_chat, and fetch_media', async () => {
  const win = { __pgHollow: { tokens: { SNlM0e: 'tok:1', cfb2h: 'boq_test' }, streams: new Map(), reqId: 100000 } };
  let fetched = 0;
  const step = vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    window: win,
    location: { origin: 'https://gemini.google.com', pathname: '/app' },
    document: { cookie: '' },
    crypto: globalThis.crypto,
    URL,
    URLSearchParams,
    TextEncoder,
    TextDecoder,
    AbortController,
    btoa,
    atob,
    setTimeout,
    clearTimeout,
    fetch: async () => { fetched++; return { ok: true, status: 200, headers: new Headers(), text: async () => '[]' }; },
  });
  const badRpc = await step('batchexecute', { rpcId: 'EVIL99', payload: [] });
  assert.equal(badRpc.ok, false);
  assert.equal(badRpc.stage, 'rpc_not_allowed');
  const badCid = await step('delete_failed_chat', { conversationId: '../etc/passwd' });
  assert.equal(badCid.ok, false);
  assert.equal(badCid.stage, 'invalid_conversation_id');
  const badMedia = await step('fetch_media', { url: 'https://evil.example.com/secret.png' });
  assert.equal(badMedia.ok, false);
  assert.equal(badMedia.stage, 'url_not_allowed');
  assert.equal(fetched, 0);
});

test('hollow.js fetch_video reads the turn, downloads a ready video in-page, and never returns its link', async () => {
  const signed = 'https://contribution-qw.usercontent.google.com/download?c=SIGNED_SECRET&filename=video.mp4';
  const cand = (status, video, progress) => {
    const c = ['rc_1', ['Your video is ready!']];
    c[8] = [status];
    const rich = [];
    if (video) { const info = []; info[7] = ['https://lh3.googleusercontent.com/gg/thumb', video]; rich[59] = [[[[info]]]]; }
    if (progress) rich[6] = [1];
    c[12] = rich;
    return c;
  };
  let turns = [];
  const downloads = [];
  let tooLarge = false, cancelled = false, released = false;
  const step = vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    window: { __pgHollow: { tokens: { SNlM0e: 'tok:1' }, streams: new Map(), reqId: 100000 } },
    location: { origin: 'https://gemini.google.com', pathname: '/app' },
    document: { cookie: '' }, crypto: globalThis.crypto, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, btoa, atob, setTimeout, clearTimeout,
    fetch: async (url, init) => {
      if (url.startsWith('https://gemini.google.com/_/BardChatUi/data/batchexecute')) {
        assert.ok(url.includes('rpcids=hNvQHb'));
        assert.ok(decodeURIComponent(init.body).includes('c_0123456789abcdef'));
        const row = JSON.stringify([['wrb.fr', 'hNvQHb', JSON.stringify([turns]), null, null, null, 'generic']]);
        return { ok: true, status: 200, text: async () => `)]}'\n\n${row.length}\n${row}\n` };
      }
      downloads.push(url);
      const mp4 = new Uint8Array([0, 0, 0, 24, 0x66, 0x74, 0x79, 0x70, 0x6d, 0x70, 0x34, 0x32]);
      if (tooLarge) return { ok: true, headers: new Headers(), body: { getReader: () => ({
        read: async () => ({ value: { byteLength: 101 * 1024 * 1024 } }),
        cancel: async () => { cancelled = true; }, releaseLock: () => { released = true; },
      }) } };
      return new Response(mp4);
    },
  });
  const read = () => step('fetch_video', { conversationId: 'c_0123456789abcdef', replyId: 'r_2' });
  turns = [[['c_0123456789abcdef', 'r_2'], null, null, [[cand(2, null, true)]]]];
  assert.equal((await read()).state, 'working', 'rendering');
  turns = [[['c_0123456789abcdef', 'r_2'], null, null, [[cand(2, null, false)]]]];
  assert.equal((await read()).state, 'working', 'a finished reply can still be rendering its video');
  turns[0][3][0][0][1][0] = "You're out of videos for now. Try tomorrow.";
  assert.equal((await read()).state, 'stopped', 'a quota refusal has no video to poll for');
  const failure = 'The music generation could not be completed due to a technical issue. Please try again in a moment.';
  turns[0][3][0][0][1][0] = failure;
  const failed = await read();
  assert.equal(failed.state, 'stopped');
  assert.equal(failed.reason, failure);
  turns = [[['c_0123456789abcdef', 'r_2'], null, null, [[cand(1, null, false)]]]];
  assert.equal((await read()).state, 'working', 'status 1: Veo still going');
  turns = [[['c_0123456789abcdef', 'r_2'], null, null, [[cand(3, null, false)]]]];
  const stopped = await read();
  assert.equal(stopped.state, 'stopped');
  assert.equal(stopped.reason, 'Your video is ready!');
  turns = [[['c_0123456789abcdef', 'r_1'], null, null, [[cand(2, null, false)]]], [['c_0123456789abcdef', 'r_2'], null, null, [[cand(2, signed, false)]]]];
  turns[1][3][0][0][12] = { SIGNED_SECRET: signed };
  const ready = await read();
  assert.equal(ready.state, 'ready', 'the matching reply, not the first turn');
  assert.equal(Buffer.from(ready.base64, 'base64').subarray(4, 8).toString(), 'ftyp');
  assert.deepEqual(downloads, [signed]);
  assert.equal(JSON.stringify(ready).includes('SIGNED_SECRET'), false, 'the signed link stays in the page');
  turns = [[['c_0123456789abcdef', 'r_2'], null, null, [[cand(2, 'https://evil.example.com/download?x', false)]]]];
  assert.equal((await read()).state, 'working', 'only a Google download link counts as the video');
  assert.equal(downloads.length, 1);
  tooLarge = true;
  turns = [[['c_0123456789abcdef', 'r_2'], null, null, [[cand(2, signed, false)]]]];
  assert.equal((await read()).stage, 'too_large');
  assert.ok(cancelled && released);
  // Without the video's own reply id: any turn but the opening one, and none yet is "missing".
  turns = [[['c_0123456789abcdef', 'r_1'], null, null, [[cand(2, null, false)]]]];
  assert.equal((await step('fetch_video', { conversationId: 'c_0123456789abcdef', skipReplyId: 'r_1' })).state, 'missing');
  turns = [[['c_0123456789abcdef', 'r_2'], null, null, [[cand(2, null, true)]]], ...turns];
  assert.equal((await step('fetch_video', { conversationId: 'c_0123456789abcdef', skipReplyId: 'r_1' })).state, 'working');
  assert.equal((await step('fetch_video', { conversationId: '../x' })).stage, 'invalid_conversation_id');
});

test('hollow.js reads only the matching research plan and report and never returns RPC errors', async () => {
  const args = { conversationId: 'c_0123456789abcdef', replyId: 'r_01234567' };
  const candidate = [];
  const turns = [[[args.conversationId, args.replyId], null, null, [[candidate]]]];
  let fail = false;
  const step = vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    window: { __pgHollow: { tokens: { SNlM0e: 'token' }, streams: new Map(), reqId: 100000 } },
    location: { origin: 'https://gemini.google.com', pathname: '/app' },
    document: { cookie: '' }, crypto: globalThis.crypto, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, btoa, atob, setTimeout, clearTimeout,
    fetch: async () => ({ ok: true, status: 200, text: async () =>
      JSON.stringify([['wrb.fr', 'hNvQHb', fail ? null : JSON.stringify([turns]), null, null, [13, 'private error detail']]]) }),
  });
  candidate[12] = [{ 56: ['Title', [[1, 'Web', '(1) Read']], 'A few minutes'] }];
  assert.equal((await step('fetch_research_plan', args)).plan, '(1) Read');
  assert.equal((await step('fetch_research_plan', { ...args, replyId: 'r_99999999' })).state, 'missing');
  const start = () => step('fetch_research_start', args);
  turns.push([[args.conversationId, 'r_00000000']]); // An earlier version of the plan.
  assert.equal((await start()).state, 'plan');
  turns.unshift([[args.conversationId, 'private error detail']]);
  assert.equal((await start()).ok, false);
  turns[0][0][1] = 'r_12345678';
  assert.equal(JSON.stringify(await start()), JSON.stringify({ ok: true, state: 'running', replyId: 'r_12345678' }));
  assert.equal((await step('fetch_research_start', { ...args, replyId: 'r_99999999' })).ok, false);
  candidate[8] = [1];
  assert.equal((await step('fetch_research', args)).state, 'working');
  const page = [null, null, null, [['icon', 'https://example.org', 'Example']]];
  candidate[30] = [[null, null, null, null, 'Report [cite: 1]', [['[cite: 1]'], [page]]]];
  const ready = await step('fetch_research', args);
  assert.equal(ready.markdown, 'Report [cite: 1]');
  assert.equal(JSON.stringify(ready.sources), '[[1,"https://example.org","Example"]]');
  fail = true;
  const error = await step('fetch_research', args);
  assert.equal(error.ok, false);
  assert.ok(!JSON.stringify(error).includes('private error detail'));
});

test('hollow.js list_chat_ids returns only chat ids, pinned and not, never titles', async () => {
  const pages = { 1: [['c_aaaaaaaa11112222', 'Pinned secret title', true]], 0: [['c_bbbbbbbb33334444', 'My private chat'], ['c_aaaaaaaa11112222', 'dup'], ['../evil', 'x']] };
  const step = vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    window: { __pgHollow: { tokens: { SNlM0e: 'tok:1' }, streams: new Map(), reqId: 100000 } },
    location: { origin: 'https://gemini.google.com', pathname: '/app' },
    document: { cookie: '' }, crypto: globalThis.crypto, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, btoa, atob, setTimeout, clearTimeout,
    fetch: async (url, init) => {
      const rpc = new URL(url).searchParams.get('rpcids');
      const payload = JSON.parse(JSON.parse(new URLSearchParams(init.body).get('f.req'))[0][0][1]);
      // Chats in a notebook come only from that notebook's own list.
      const body = rpc === 'CNgdBe' ? [null, null, [['notebooks/11111111-2222-4333-8444-555555555555', ['Secret notebook name']], ['../evil', ['x']]]]
        : rpc === 'MaZiqc' && payload[2][3] === 'notebooks/11111111-2222-4333-8444-555555555555' ? [null, null, [['c_cccccccc55556666', 'Notebook chat title']]]
        : rpc === 'MaZiqc' ? [null, null, pages[payload[2][0]]] : assert.fail(`unexpected ${rpc}`);
      const row = JSON.stringify([['wrb.fr', rpc, JSON.stringify(body), null, null, null, 'generic']]);
      return { ok: true, status: 200, text: async () => `)]}'\n\n${row.length}\n${row}\n` };
    },
  });
  const res = await step('list_chat_ids', {});
  assert.equal(JSON.stringify(res), JSON.stringify({ ok: true, ids: ['c_aaaaaaaa11112222', 'c_bbbbbbbb33334444', 'c_cccccccc55556666'] }));
  assert.equal(JSON.stringify(res).includes('notebook'), false);
  assert.equal(JSON.stringify(res).includes('title'), false);
});

test('hollow.js notebook steps check arguments without exposing private names', async () => {
  const NB = '11111111-2222-4333-8444-555555555555';
  const sent = [];
  let reply = {}, error = {};
  const step = vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    window: { __pgHollow: { tokens: { SNlM0e: 'tok:1' }, streams: new Map(), reqId: 100000 } },
    location: { origin: 'https://gemini.google.com', pathname: '/app' },
    document: { cookie: '' }, crypto: globalThis.crypto, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, btoa, atob, setTimeout, clearTimeout,
    fetch: async (url, init) => {
      const rpc = new URL(url).searchParams.get('rpcids');
      sent.push([rpc, JSON.parse(JSON.parse(new URLSearchParams(init.body).get('f.req'))[0][0][1])]);
      const row = JSON.stringify([error[rpc] ? ['wrb.fr', rpc, null, null, null, error[rpc]] : ['wrb.fr', rpc, JSON.stringify(reply[rpc]), null, null, null, 'generic']]);
      return { ok: true, status: 200, text: async () => `)]}'\n\n${row.length}\n${row}\n` };
    },
  });
  // Bad arguments never reach Gemini.
  for (const [name, args, stage] of [['notebook_exists', {}, 'invalid_arguments'], ['create_notebook', { name: '' }, 'invalid_name'],
    ['create_notebook', { name: 'a\nb' }, 'invalid_name'], ['move_to_notebook', { conversationId: '../x', notebookId: NB }, 'invalid_arguments'],
    ['move_to_notebook', { conversationId: 'c_0123456789abcdef', notebookId: 'notebooks/../x' }, 'invalid_arguments'],
    ['delete_notebook', { notebookId: 'x' }, 'invalid_arguments']]) {
    assert.equal((await step(name, args)).stage, stage);
  }
  assert.equal(sent.length, 0);
  reply = { CNgdBe: [null, null, [[`notebooks/${NB}`, ['Progravity: app', 'secret description']], ['22222222-2222-4333-8444-555555555555', ['Holiday plans']], ['bad', ['Progravity: x']]]] };
  assert.equal(JSON.stringify(await step('notebook_exists', { notebookId: NB })), JSON.stringify({ ok: true, exists: true }));
  const matches = before => step('notebook_matches', { name: 'Progravity: app', before });
  assert.equal((await matches()).stage, 'list_failed');
  const populated = reply.CNgdBe;
  reply.CNgdBe = [null, null, null, [[1, 'a', 'b'], [2, 'c', 'd']]];
  assert.equal(JSON.stringify(await matches()), JSON.stringify({ ok: true, ids: [] }));
  assert.equal((await step('notebook_exists', { notebookId: NB })).exists, false);
  reply.CNgdBe = [null, null, null, [['unknown']]];
  assert.equal((await matches()).stage, 'list_failed');
  assert.equal((await step('notebook_exists', { notebookId: NB })).stage, 'list_failed');
  reply.CNgdBe = populated;
  reply.CNgdBe[2].pop();
  assert.equal(JSON.stringify(await matches()), JSON.stringify({ ok: true, ids: [NB] }));
  assert.equal((await matches([NB])).ids.length, 0);
  assert.equal((await matches([])).stage, 'list_failed');
  reply.MaZiqc = [null, null, [['c_12345678']]];
  assert.equal((await matches([])).ids.length, 0);
  reply.MaZiqc[2] = [];
  assert.equal((await matches([])).ids[0], NB);
  // Live 2026-12-21: Gemini lists an empty notebook as a bare [].
  reply.MaZiqc = [];
  assert.equal((await matches([])).ids[0], NB);
  reply.MaZiqc = [null];
  assert.equal((await matches([])).stage, 'list_failed');
  reply.CNgdBe[2][1][1][0] = 'Progravity: app';
  assert.equal((await matches([])).ids.length, 0);
  reply = { oMH3Zd: [`notebooks/${NB}`, true] };
  assert.equal(JSON.stringify(await step('create_notebook', { name: 'Progravity: app' })), JSON.stringify({ ok: true, id: NB }));
  assert.equal(sent.at(-1)[1][0][0], 'Progravity: app');
  reply = { oMH3Zd: null };
  assert.equal((await step('create_notebook', { name: 'Progravity: app' })).ok, false);
  reply = { MUAZcd: [null, ['c_0123456789abcdef', 'A private title']] };
  assert.equal(JSON.stringify(await step('move_to_notebook', { conversationId: 'c_0123456789abcdef', notebookId: NB })), JSON.stringify({ ok: true }));
  assert.equal(JSON.stringify(sent.at(-1)[1]), JSON.stringify([null, [['bot_id', 'bot_project_metadata']], ['c_0123456789abcdef', null, null, null, null, null, null, `notebooks/${NB}`, null, null, null, null, null, [2]]]));
  // A reply about another chat is not a confirmation.
  reply = { MUAZcd: [null, ['c_ffffffffffffffff', 'x']] };
  assert.equal((await step('move_to_notebook', { conversationId: 'c_0123456789abcdef', notebookId: NB })).ok, false);
  // Gemini's errors as seen live 2026-12-20: a deleted conversation, then a missing notebook.
  error = { MUAZcd: [5, null, [['type.googleapis.com/assistant.boq.bard.application.BardErrorInfo', [1201, null, "Couldn't find conversation. (1201)"]]]] };
  assert.equal(JSON.stringify(await step('move_to_notebook', { conversationId: 'c_0123456789abcdef', notebookId: NB })), JSON.stringify({ ok: false, stage: 'conversation_gone', status: 200 }));
  error = { MUAZcd: [13] };
  assert.equal(JSON.stringify(await step('move_to_notebook', { conversationId: 'c_0123456789abcdef', notebookId: NB })), JSON.stringify({ ok: false, stage: 'move_failed', status: 200, error: 13 }));
  // Deleting a notebook: Gemini answers [], or (gone, or an outage) 13 with reason 1160.
  error = {}; reply = { MaZiqc: [null, null, [['c_12345678', 'private']]], Nwkn9: [] };
  assert.equal(JSON.stringify(await step('delete_notebook', { notebookId: NB })), JSON.stringify({ ok: true, occupied: true }));
  reply.MaZiqc = [null];
  assert.equal((await step('delete_notebook', { notebookId: NB })).stage, 'list_failed');
  assert.ok(!sent.some(([rpc]) => rpc === 'Nwkn9'));
  reply.MaZiqc = [null, null, []];
  assert.equal(JSON.stringify(await step('delete_notebook', { notebookId: `notebooks/${NB}` })), JSON.stringify({ ok: true }));
  assert.equal(JSON.stringify(sent.at(-1)), JSON.stringify(['Nwkn9', [`notebooks/${NB}`]]));
  // An empty notebook, as Gemini lists it live (a bare []), is deleted too.
  sent.length = 0; reply.MaZiqc = [];
  assert.equal(JSON.stringify(await step('delete_notebook', { notebookId: NB })), JSON.stringify({ ok: true }));
  assert.equal(JSON.stringify(sent.at(-1)), JSON.stringify(['Nwkn9', [`notebooks/${NB}`]]));
  error = { Nwkn9: [13, null, [['type.googleapis.com/assistant.boq.bard.application.BardErrorInfo', [1160, null, "Can't reach Gemini Notebook at the moment. Try again later. (1160)"]]]] };
  assert.equal(JSON.stringify(await step('delete_notebook', { notebookId: NB })), JSON.stringify({ ok: false, stage: 'delete_failed', status: 200, error: 13 }));
});

test('hollow.js fetch_usage returns only parsed 5-hourly and weekly pools', async () => {
  const step = vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    window: {},
    location: { origin: 'https://gemini.google.com', pathname: '/app' },
    document: { cookie: '' },
    crypto: globalThis.crypto,
    URL,
    URLSearchParams,
    TextEncoder,
    TextDecoder,
    AbortController,
    btoa,
    atob,
    setTimeout,
    clearTimeout,
    fetch: async url => {
      assert.ok(url.includes('GEMINI_WEB_GRAPHQL/executeQuery'));
      return {
        ok: true,
        status: 200,
        json: async () => [{
          data: {
            viewer: {
              if_can_see_usage_limits: {
                rpcs: {
                  getUsageInfo: {
                    pools: [
                      { poolType: 'GXU_FIVE_HOURLY', percentageUsed: 0.25, gxu: { windowRefreshesAt: '2026-12-07T18:30:00Z' } },
                      { poolType: 'GXU_WEEKLY', percentageUsed: 0.08, gxu: { windowRefreshesAt: '2026-12-14T18:30:00Z' } },
                    ],
                  },
                },
              },
            },
          },
        }],
      };
    },
  });
  const usage = await step('fetch_usage', {});
  assert.equal(usage.ok, true);
  assert.equal(usage.current.used, 25);
  assert.equal(usage.weekly.used, 8);
});

test('hollow.js standalone BotGuard decodes Waa/Create challenge, passes JRb flags, and rejects untrusted script origins', async () => {
  const encodeChallenge = arr => {
    const raw = Buffer.from(JSON.stringify(arr), 'utf8');
    const shifted = Buffer.alloc(raw.length);
    for (let i = 0; i < raw.length; i++) shifted[i] = (raw[i] - 97) & 0xff;
    return shifted.toString('base64');
  };
  let seenArgs = null;
  const win = {
    WIZ_global_data: { d2zJAe: 'AIzaSyTestKey1234567890123456789012345', SNlM0e: 'xsrf', cfb2h: 'boq_test' },
  };
  const doc = {
    cookie: 'SAPISID=secret',
    head: {
      appendChild(el) {
        if (String(el.src).startsWith('https://www.google.com/js/bg/')) {
          win.mockBg = {
            a(bytecode, cb, asyncFlag, _r, _g, flags, oa5) {
              seenArgs = { bytecode, asyncFlag, flags, oa5 };
              cb(resolve => resolve('!mock_standalone_token'), () => {});
            },
          };
          el.onload();
        } else {
          el.onerror();
        }
      },
    },
    querySelector: () => ({ nonce: 'test-nonce' }),
    createElement: () => ({ remove() {} }),
  };
  const goodB64 = encodeChallenge([
    'bfkj',
    null,
    ['//www.google.com/js/bg/test123.js'],
    'hash1',
    'BYTECODE',
    'mockBg',
    null,
    JSON.stringify([null, null, null, null, 7, [[10, 20], [99, 60]]]),
  ]);
  const step = vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    window: win,
    location: { origin: 'https://gemini.google.com', pathname: '/app' },
    document: doc,
    crypto: globalThis.crypto,
    URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, btoa, atob, setTimeout, clearTimeout,
    fetch: async url => {
      assert.ok(url.includes('Waa/Create'));
      return { ok: true, status: 200, json: async () => [null, goodB64] };
    },
  });
  const boot = await step('bootstrap', {});
  assert.equal(boot.bgReady, true);
  assert.equal(boot.bgStage, 'ok');
  assert.deepEqual(JSON.parse(JSON.stringify(seenArgs)), { bytecode: 'BYTECODE', asyncFlag: true, flags: [[10, 99], [1, 2]], oa5: 7 });

  // Failure case: untrusted script origin must be blocked before DOM injection.
  let injected = false;
  const badB64 = encodeChallenge(['bfkj', null, ['https://evil.example.com/js/bg/pwn.js'], 'h', 'BC', 'x']);
  const stepBad = vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    window: { WIZ_global_data: { d2zJAe: 'AIzaSyTestKey1234567890123456789012345', SNlM0e: 'xsrf' } },
    location: { origin: 'https://gemini.google.com', pathname: '/app' },
    document: {
      cookie: 'SAPISID=secret',
      head: { appendChild() { injected = true; } },
      querySelector: () => null,
      createElement: () => ({ remove() {} }),
    },
    crypto: globalThis.crypto,
    URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, btoa, atob, setTimeout, clearTimeout,
    fetch: async () => ({ ok: true, status: 200, json: async () => [null, badB64] }),
  });
  const badBoot = await stepBad('bootstrap', {});
  assert.equal(badBoot.bgReady, false);
  assert.ok(badBoot.bgStage.includes('unexpected_bg_script_origin'));
  assert.equal(injected, false);
});

test('hollow reconnects from the last complete sequence in a batch and drops partial frames', async () => {
  const streams = new Map();
  const polls = [];
  const frame = items => {
    const body = JSON.stringify(items);
    return `${body.length}\n${body}`;
  };
  const first = frame([[1, [[[99, 'nested']]]], [2, ['noop']]]);
  const last = frame([[3, ['close']]]);
  const window = { __pgHollow: { streams, tokens: { d2zJAe: 'test' } } };
  const step = vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    window,
    document: { cookie: '' }, location: { origin: 'https://gemini.google.com' },
    crypto: globalThis.crypto, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, btoa, atob,
    setTimeout: fn => queueMicrotask(fn),
    fetch: async (url, opts) => {
      if (opts.body === 'count=0') return { status: 200, headers: { get: () => 'test' }, text: async () => '["c","test"]' };
      polls.push(new URL(url).searchParams.get('AID'));
      if (polls.length > 1 && polls.length < 7) throw new TypeError('temporary outage');
      if (polls.length > 7) return { status: 500 };
      return new Response(polls.length === 1 ? first + last.slice(0, 6) : last);
    },
  });
  assert.ok((await step('open_stream', { id: 'test' })).ok);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(polls, ['0', '2', '2', '2', '2', '2', '2']);
  const drained = window.__pgHollow.drain('test');
  assert.equal(drained.data, first + last);
  assert.equal(window.__pgHollow.drain('test').missing, true);
  assert.deepEqual(Object.keys(drained).sort(), ['data', 'done', 'error', 'pollErrors', 'polls', 'reconnecting', 'status']);
  assert.equal(drained.polls, 7);
  assert.equal(drained.pollErrors, 5);
  assert.equal(drained.reconnecting, false);
});

test('hollow ends the stream on a frame over the core\'s 2 MiB limit instead of buffering it', async () => {
  for (const body of [`${3 * 1024 * 1024}\n[[1,`, '9'.repeat(40)]) {
    const streams = new Map();
    let polls = 0;
    const step = vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
      window: { __pgHollow: { streams, tokens: { d2zJAe: 'test' } } },
      document: { cookie: '' }, location: { origin: 'https://gemini.google.com' },
      crypto: globalThis.crypto, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, btoa, atob,
      setTimeout: fn => queueMicrotask(fn),
      fetch: async (url, opts) => {
        if (opts.body === 'count=0') return { status: 200, headers: { get: () => 'test' }, text: async () => '["c","test"]' };
        polls++;
        return new Response(body);
      },
    });
    assert.ok((await step('open_stream', { id: 'test' })).ok);
    await new Promise(resolve => setImmediate(resolve));
    const drained = await step('drain_stream', { id: 'test' });
    assert.equal(drained.error, 'frame_too_large');
    assert.equal(drained.data, '');
    assert.equal(polls, 1, 'no reconnect after the stream is refused');
  }
});

test('failed hollow starts release the downlink, successful starts keep it for draining', async () => {
  const streams = new Map();
  const state = { streams, tokens: { d2zJAe: 'test', PI9WOb: 'test' }, bgMgrKey: 'stub' };
  let signal, failure;
  const step = vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    window: { __pgHollow: state, default_BardChatUi: { stub: () => ({ snapshot: async () => '!mock' }) } },
    document: { cookie: '' }, location: { origin: 'https://gemini.google.com' },
    crypto: globalThis.crypto, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, btoa, atob,
    setTimeout: (fn, ms) => ms < 1000 ? setTimeout(fn, ms) : setTimeout(fn, ms).unref(),
    fetch: async (_, opts) => {
      if (opts.body === 'count=0') return { status: 200, headers: { get: () => 'test' }, text: async () => '["c","test"]' };
      if (opts.method === 'GET') {
        signal = opts.signal;
        streams.get('test').acked = true;
        return new Promise((_, reject) => signal.addEventListener('abort', () => reject(new Error('closed'))));
      }
      if (failure === 'throw') throw new Error('offline');
      return { status: failure && !opts.body.startsWith('count=1&ofs=0') ? 503 : 200 };
    },
  });
  for (failure of ['batch', 'second', 'throw', null]) {
    const start = step('start_turn', { id: 'test', prompt: 'test', batchOfs01: failure === 'batch' });
    if (failure === 'throw') await assert.rejects(start, /offline/);
    else assert.equal((await start).ok, !failure);
    assert.equal(signal.aborted, !!failure);
    assert.equal(streams.size, failure ? 0 : 1);
  }
  await step('close_stream', { id: 'test' });
});

test('hollow.js errors leave the page only as allowlisted codes, never the text they failed on', async () => {
  // Every failure below carries a fake token or upload URL in its message; none may come back.
  const SECRET = 'SAPISID=secret https://push.clients6.google.com/upload/?upload_id=leak';
  const CODES = new Set(['ok', 'invalid_token', 'unexpected', 'bad_json', 'fetch_failed', 'aborted', 'timeout', 'http_500', 'ofs01_batch_network', 'botguard_unavailable:unexpected']);
  const clean = (what, value) => {
    const text = JSON.stringify(value) ?? '';
    for (const bit of ['SAPISID', 'secret', 'upload_id', 'push.clients6', 'leak', 'Unexpected token']) {
      assert.ok(!text.includes(bit), `${what} leaked ${bit}: ${text}`);
    }
  };
  const codeOf = (what, code) => {
    assert.ok(CODES.has(code), `${what}: ${code} is not an allowlisted code`);
  };
  const base = { location: { origin: 'https://gemini.google.com', pathname: '/app' }, crypto: globalThis.crypto, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, btoa, atob, clearTimeout };
  const page = (extra, fetch) => vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    ...base,
    setTimeout: (fn, ms) => ms < 1000 ? setTimeout(fn, ms) : setTimeout(fn, ms).unref(),
    document: { cookie: 'SAPISID=secret', querySelector: () => null, createElement: () => ({ remove() {} }), head: { appendChild() {} } },
    fetch,
    ...extra,
  });
  const wiz = { WIZ_global_data: { d2zJAe: 'AIzaSyTestKey1234567890123456789012345', SNlM0e: 'xsrf', PI9WOb: 'server' } };

  // Standalone BotGuard: Waa/Create throws, then answers text that is not JSON.
  for (const [thrown, want] of [[new Error(SECRET), 'unexpected'], [new SyntaxError(`Unexpected token 'S', "${SECRET}" is not valid JSON`), 'bad_json'], [new TypeError(SECRET), 'unexpected']]) {
    const step = page({ window: { ...wiz } }, async () => ({ ok: true, status: 200, json: async () => { throw thrown; } }));
    const boot = await step('bootstrap', {});
    clean('bootstrap', boot);
    codeOf('bootstrap bgStage', boot.bgStage);
    assert.equal(boot.bgStage, want);
    const status = await step('botguard_status', {});
    clean('botguard_status', status);
    codeOf('botguard_status stage', status.stage);
  }

  // The page's own BotGuard manager throws while making a token.
  const mgrState = { tokens: { ...wiz.WIZ_global_data }, streams: new Map(), bgMgrKey: 'stub' };
  const mgrPage = page({ window: { __pgHollow: mgrState, default_BardChatUi: { stub: () => ({ snapshot: async () => { throw new Error(SECRET); } }) } } }, async () => { throw new TypeError(SECRET); });
  const mgrStatus = await mgrPage('botguard_status', {});
  clean('botguard_status (page manager)', mgrStatus);
  assert.equal(mgrStatus.stage, 'unexpected');
  const refused = await mgrPage('start_turn', { id: 'mgr', prompt: 'test' });
  clean('start_turn (no token)', refused);
  codeOf('start_turn stage', refused.stage);
  codeOf('start_turn bgStage', refused.bgStage);

  // A start whose uplink fails on the network, and downlinks that fail on the network or with a status.
  for (const downlink of ['throw', 500]) {
    const streams = new Map();
    const state = { streams, tokens: { d2zJAe: 'test', PI9WOb: 'test' }, bgMgrKey: 'stub' };
    let uplinkThrows = true;
    const delays = [];
    const step = page({ setTimeout: (fn, ms) => {
      if (ms >= 1000 && ms <= 8000) { delays.push(ms); return setTimeout(fn, 1); }
      return setTimeout(fn, ms).unref();
    }, window: { __pgHollow: state, default_BardChatUi: { stub: () => ({ snapshot: async () => '!mock' }) } } }, async (_, opts) => {
      if (opts.body === 'count=0') return { status: 200, headers: { get: () => 'test' }, text: async () => '["c","test"]' };
      if (opts.method === 'GET') {
        if (downlink === 'throw') throw new TypeError(SECRET);
        return { ok: false, status: downlink, body: null };
      }
      if (uplinkThrows) throw new TypeError(SECRET);
      return { status: 200 };
    });
    const failed = await step('start_turn', { id: 't', prompt: 'test', batchOfs01: true });
    clean('start_turn (uplink)', failed);
    assert.equal(failed.stage, 'ofs01_batch_network');
    assert.equal(failed.error, 'fetch_failed');
    uplinkThrows = false;
    assert.equal((await step('start_turn', { id: 't', prompt: 'test', batchOfs01: true })).ok, true);
    let drained;
    for (let i = 0; i < 60; i++) {
      drained = await step('drain_stream', { id: 't' });
      if (drained.error) break;
      await new Promise(r => setTimeout(r, 50));
    }
    clean('drain_stream', drained);
    assert.equal(drained.error, downlink === 'throw' ? 'fetch_failed' : 'http_500');
    assert.deepEqual(delays.slice(-7), downlink === 'throw' ? [1000, 2000, 4000, 8000, 8000, 8000, 8000] : []);
    await step('close_stream', { id: 't' });
  }

  // An unknown step throws a fixed code, not the name it was given.
  const any = page({ window: { ...wiz } }, async () => ({}));
  await assert.rejects(any(SECRET, {}), err => err.message === 'unknown_step');
});

test('hollow.js sends an upload to Google part by part, in order, keeps no part, and returns only the file reference', async () => {
  const tokens = { qKIAYe: 'PUSHID-secret', Ylro7b: 'PCTX-secret', SNlM0e: 'xsrf' };
  const state = { tokens, streams: new Map() };
  const posted = [];
  let partStatus = 200;
  let finalize = 200;
  let granularity = '262144';
  const run = (fetch, st = state) => vm.runInNewContext(source('../src-tauri/src/hollow.js'), {
    window: { __pgHollow: st }, document: { cookie: 'SAPISID=secret' }, location: { origin: 'https://gemini.google.com' },
    crypto: globalThis.crypto, URL, URLSearchParams, TextEncoder, TextDecoder, AbortController, btoa, atob, Blob, setTimeout, clearTimeout,
    fetch,
  });
  const step = run(async (url, opts) => {
    posted.push({ url, headers: opts.headers, body: opts.body });
    const command = opts.headers['X-Goog-Upload-Command'];
    if (command === 'start') {
      const headers = { 'x-goog-upload-url': `https://push.clients6.google.com/upload/?upload_id=SECRET_UPLOAD_ID${posted.length}`, 'x-goog-upload-chunk-granularity': granularity };
      return { ok: true, status: 200, headers: { get: name => headers[name] ?? null } };
    }
    if (command === 'upload') return { ok: partStatus === 200, status: partStatus, text: async () => '' };
    return { ok: finalize === 200, status: finalize, text: async () => '/contrib_service/ttl_1d/abc' };
  });
  const b64 = bytes => Buffer.from(bytes).toString('base64');
  const MiB = 1024 * 1024;
  const parts = [new Uint8Array(4 * MiB).fill(1), new Uint8Array(4 * MiB).fill(2), new Uint8Array(10).fill(3)];
  const sizeOf = list => list.reduce((n, p) => n + p.length, 0);
  const send = async (uploadId, list, total = list.length, size = sizeOf(list), from = 0) => {
    for (const [i, bytes] of list.entries()) {
      const index = from + i;
      const r = await step('upload_part', { uploadId, index, total, size, base64: b64(bytes), ...(index === 0 ? { filename: 'clip.mp4' } : {}) });
      if (!r.ok || index === total - 1) return r;
    }
    return { ok: true };
  };
  const secretFree = value => {
    const text = JSON.stringify(value);
    for (const bit of ['secret', 'SECRET', 'PUSHID', 'PCTX', 'upload_id']) assert.ok(!text.includes(bit), `${bit} in ${text}`);
  };

  const stalled = run((_url, { signal }) => new Promise(resolve => {
    signal.addEventListener('abort', () => resolve({ ok: false, status: 0, headers: new Map() }));
  }));
  const pending = stalled('upload_part', { uploadId: 'upload-stalled', index: 0, total: 1, size: 1, base64: 'YQ==' });
  await stalled('upload_abort', { uploadId: 'upload-stalled' });
  assert.equal((await pending).ok, false);
  assert.equal(state.uploads.size, 0);

  // Part 0 opens the upload with the whole size; each part goes on at its offset as it arrives,
  // the last one finalizes, and only the file reference comes back.
  const done = await send('upload-one', parts);
  secretFree(done);
  assert.deepEqual({ ...done }, { ok: true, status: 200, fileRef: '/contrib_service/ttl_1d/abc', bytes: 8 * MiB + 10 });
  assert.deepEqual(posted.map(p => [p.headers['X-Goog-Upload-Command'], p.headers['X-Goog-Upload-Offset'] ?? null]),
    [['start', null], ['upload', '0'], ['upload', String(4 * MiB)], ['upload, finalize', String(8 * MiB)]]);
  assert.equal(posted[0].headers['X-Goog-Upload-Header-Content-Length'], String(8 * MiB + 10));
  assert.equal(posted[0].body, 'File name: clip.mp4');
  assert.deepEqual(posted.slice(1).map(p => [p.body.length, p.body[0]]), [[4 * MiB, 1], [4 * MiB, 2], [10, 3]], 'each part is one request body');
  assert.ok(posted.slice(1).every(p => p.url === posted.slice(1)[0].url && p.url.startsWith('https://push.clients6.google.com/upload/')));
  assert.equal(state.uploads.size, 0, 'a finished upload is forgotten');

  // While an upload runs, the page keeps its address and offset, never a part.
  await send('upload-mid', parts.slice(0, 1), 3, sizeOf(parts));
  assert.deepEqual(Object.keys(state.uploads.get('upload-mid')).sort(), ['controller', 'next', 'size', 'total', 'touched', 'url']);
  assert.deepEqual({ ...await step('upload_abort', { uploadId: 'upload-mid' }) }, { ok: true });
  assert.equal(state.uploads.has('upload-mid'), false, 'abort forgets it');

  // Out of order, a short middle part, a wrong last part, a size the parts cannot add up to,
  // a bad ID, or an index past the total are refused before any request.
  posted.length = 0;
  for (const [what, args] of [
    ['starts at 1', { uploadId: 'upload-two', index: 1, total: 2, size: 4 * MiB + 10, base64: b64(parts[2]) }],
    ['short middle part', { uploadId: 'upload-shm', index: 0, total: 2, size: 4 * MiB + 10, base64: b64(parts[2]) }],
    ['last part not the rest', { uploadId: 'upload-big', index: 0, total: 1, size: 10, base64: b64(new Uint8Array(11)) }],
    ['size too large for total', { uploadId: 'upload-sz1', index: 0, total: 1, size: 4 * MiB + 1, base64: b64(parts[2]) }],
    ['size too small for total', { uploadId: 'upload-sz2', index: 0, total: 2, size: 4 * MiB, base64: b64(parts[0]) }],
    ['empty', { uploadId: 'upload-nil', index: 0, total: 1, size: 0, base64: '' }],
    ['bad ID', { uploadId: 'x', index: 0, total: 1, size: 10, base64: b64(parts[2]) }],
    ['index past total', { uploadId: 'upload-pst', index: 3, total: 2, size: 4 * MiB + 10, base64: b64(parts[2]) }],
  ]) {
    const r = await step('upload_part', args);
    assert.equal(r.ok, false, what);
    secretFree(r);
  }
  assert.equal(posted.length, 0, 'nothing refused reaches Google');
  await send('upload-skip', parts.slice(0, 1), 3, sizeOf(parts));
  assert.equal((await step('upload_part', { uploadId: 'upload-skip', index: 2, total: 3, size: sizeOf(parts), base64: b64(parts[2]) })).stage, 'part_out_of_order');
  assert.equal(state.uploads.has('upload-skip'), false, 'a refused part drops the upload');

  // Two uploads at once never mix: each keeps its own address and offset.
  posted.length = 0;
  await send('upload-aaa', parts.slice(0, 1), 2, 4 * MiB + 5);
  await send('upload-bbb', parts.slice(0, 1), 2, 4 * MiB + 6);
  const a = await send('upload-aaa', [new Uint8Array(5)], 2, 4 * MiB + 5, 1);
  const b = await send('upload-bbb', [new Uint8Array(6)], 2, 4 * MiB + 6, 1);
  assert.deepEqual([a.bytes, b.bytes], [4 * MiB + 5, 4 * MiB + 6]);
  const urls = posted.filter(p => p.headers['X-Goog-Upload-Command'] !== 'start').map(p => p.url);
  assert.deepEqual([urls[0] === urls[2], urls[1] === urls[3], urls[0] === urls[1]], [true, true, false]);

  // A failed middle part or a failed finalize ends the upload, and the URL stays in the page.
  partStatus = 503;
  const mid = await send('upload-f1', parts);
  assert.deepEqual({ ...mid }, { ok: false, stage: 'upload_part', status: 503 });
  partStatus = 200;
  finalize = 500;
  const fin = await send('upload-f2', parts.slice(2));
  assert.deepEqual({ ...fin }, { ok: false, stage: 'upload_finalize', status: 500 });
  assert.equal(state.uploads.size, 0);
  finalize = 200;

  // A server chunk size that 4 MiB is not a multiple of is refused at the start.
  granularity = String(3 * MiB);
  const gran = await send('upload-gr', parts);
  assert.deepEqual({ ...gran }, { ok: false, stage: 'upload_granularity', status: 200, granularity: 3 * MiB });
  assert.equal(state.uploads.size, 0);
  granularity = '262144';

  // Without the upload tokens (a bootstrap is due) nothing is sent and Rust starts again.
  const noTokens = { tokens: {}, streams: new Map() };
  const boot = await run(async () => { throw new Error('no request without tokens'); }, noTokens)(
    'upload_part', { uploadId: 'upload-boot', index: 0, total: 1, size: 10, base64: b64(parts[2]) });
  assert.equal(boot.stage, 'bootstrap_required');
  assert.equal(noTokens.uploads.size, 0);

  // At most a few unfinished uploads are kept; the oldest goes first.
  for (const id of ['upload-p1', 'upload-p2', 'upload-p3', 'upload-p4', 'upload-p5']) await send(id, parts.slice(0, 1), 2, 4 * MiB + 1);
  assert.deepEqual([...state.uploads.keys()], ['upload-p2', 'upload-p3', 'upload-p4', 'upload-p5']);
});

test('smoke rejects invalid approval choices before connecting to the app', async () => {
  const script = smoke();
  for (const [answer, mode] of [['typo', 'ask'], ['allow', 'missing']]) {
    let connected = false;
    const run = vm.runInNewContext('(async () => {' + script + '})', {
      process: { argv: ['node', 'smoke', 'send', 'hello', answer, mode], env: {} },
      fetch() { connected = true; throw new Error('unexpected connection'); },
    });
    await assert.rejects(run(), /Usage: send/);
    assert.equal(connected, false);
  }
});

test('smoke explains what to do when the DevTools port is unreachable or the app window is missing', async () => {
  const script = smoke();
  for (const [env, port, failure, expectedDetail] of [
    [{}, 9333, () => Promise.reject(Object.assign(new TypeError('fetch failed'), { cause: { code: 'ECONNREFUSED' } })), /ECONNREFUSED/],
    [{ PROGRAVITY_DEVTOOLS_PORT: '9444' }, 9444, async () => ({ ok: false, status: 503 }), /HTTP 503/],
  ]) {
    let urlSeen = null;
    const run = vm.runInNewContext('(async () => {' + script + '})', {
      process: { argv: ['node', 'smoke', 'eval', '1'], env },
      fetch(url) { urlSeen = url; return failure(); },
    });
    await assert.rejects(run(), err => {
      assert.equal(urlSeen, `http://127.0.0.1:${port}/json`);
      assert.match(err.message, new RegExp(`Could not reach the WebView2 DevTools port on 127\\.0\\.0\\.1:${port}`));
      assert.match(err.message, expectedDetail);
      assert.match(err.message, /WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333/);
      assert.match(err.message, /PROGRAVITY_DEVTOOLS_PORT/);
      return true;
    });
  }

  const errors = [];
  let exitCode = null;
  const runMissing = vm.runInNewContext('(async () => {' + script + '})', {
    process: {
      argv: ['node', 'smoke', 'eval', '1'],
      env: {},
      exit(code) { exitCode = code; throw new Error('__exit__'); },
    },
    console: { error(msg) { errors.push(msg); } },
    fetch: async () => ({ ok: true, json: async () => [{ type: 'page', url: 'https://tauri.localhost/?view=tray' }] }),
  });
  await assert.rejects(runMissing(), /__exit__/);
  assert.equal(exitCode, 1);
  assert.equal(errors.length, 1);
  assert.match(errors[0], /App window not found on DevTools port 127\.0\.0\.1:9333/);
  assert.match(errors[0], /WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333/);
  assert.match(errors[0], /PROGRAVITY_DEVTOOLS_PORT/);
});

test('the readiness probe distinguishes failed, signed-out and signed-in documents without navigating', async () => {
  let location = new URL('chrome-error://chromewebdata/');
  let signedIn = true, editor = 'rich-textarea';
  const link = 'https://accounts.google.com/ServiceLogin';
  const document = { querySelector: selector => {
    if (selector === 'rich-textarea' || selector.startsWith('[role="textbox"]')) return selector === editor ? {} : null;
    if (selector.startsWith('a[aria-label')) return signedIn
      ? { getAttribute: () => 'Google Account: Test User (test@example.com)' }
      : null;
    return { href: link };
  } };
  const context = vm.createContext({ document, location });
  const ready = vm.runInContext(source('../src-tauri/src/connect.js'), context);
  assert.equal((await ready('ready', {})).failed, true);
  context.location = location = new URL('https://gemini.google.com/customize/connectors');
  assert.equal((await ready('ready', {})).signedIn, false);
  assert.equal(location.pathname, '/customize/connectors');
  location.pathname = '/app';
  signedIn = false;
  assert.equal((await ready('ready', {})).signedIn, false);
  assert.equal((await ready('ready', {})).signInUrl, link);
  assert.equal(location.pathname, '/app');
  signedIn = true;
  const signed = await ready('ready', {});
  assert.equal(signed.signedIn, true);
  assert.equal(signed.accountLabel, 'Google Account: Test User (test@example.com)');
  editor = '[role="textbox"][contenteditable="true"][aria-label="Ask Gemini"]';
  assert.equal((await ready('ready', {})).signedIn, true);
  editor = '';
  assert.equal((await ready('ready', {})).signedIn, false, 'an account alone is not a loaded editor');
  context.location = new URL(link);
  assert.equal((await ready('ready', {})).googleAccounts, true);
  context.location = new URL('https://www.google.com/sorry/index');
  assert.equal((await ready('ready', {})).robotCheck, true);
});

test('smoke clicks Stop at the quiet cutoff or total cap', async () => {
  const script = smoke();
  for (const [hasStep, elapsed, reason] of [[false, 1, 'no activity'], [true, 300, 'total time limit']]) {
    let now = 0, stopped = 0;
    const state = { conn: 'connected', perm: 'ask', running: null, attachments: [], messages: [{ role: 'gemini', done: true, id: 'old' }] };
    const ui = vm.createContext({
      progravity: { state: () => state, setPerm() {}, newChat() {}, setDraft() {} },
      document: {
        querySelector(selector) {
          if (selector === '[data-conn]') return { dataset: { conn: 'ok' } };
          if (selector.includes('aria-label="Send"')) return { click() { state.sending = true; } };
          if (selector.includes('aria-label="Stop"')) return { click() { stopped++; state.running = null; } };
          if (selector === 'article[data-live]') return state.running ? {} : null;
          if (selector.includes('[data-step]')) return state.running && hasStep ? {} : null;
          return null;
        },
        querySelectorAll() { return []; },
      },
    });
    const run = vm.runInNewContext('(async () => {' + script + '})', {
      process: { argv: ['node', 'smoke', 'send', 'hello', 'allow', 'ask'], env: { PROGRAVITY_CUTOFF: '1' } },
      fetch: async () => ({ json: async () => [{ type: 'page', url: 'https://tauri.localhost/' }] }),
      WebSocket: class {
        constructor() { queueMicrotask(() => this.onopen()); }
        send(raw) {
          const { id, params: { expression } } = JSON.parse(raw);
          const value = vm.runInContext(expression, ui);
          this.onmessage({ data: JSON.stringify({ id, result: { result: { value } } }) });
        }
      },
      Date: { now: () => now },
      setTimeout(done, ms) {
        now += ms;
        if (state.sending) state.sending = false; // idle with only the previous answer
        else if (now === 1300) state.running = 1;
        done();
      },
      console: { log() {} },
    });
    await assert.rejects(run(), { message: `Cut after ${elapsed} s (${reason}). Stop took` });
    assert.equal(stopped, 1);
  }
});

test('custom app availability needs a rendered catalog, and a Google refusal needs visible evidence', async () => {
  let create = null;
  let card = null;
  let refusal = [];
  let clock = 0;
  const context = vm.createContext({
    location: new URL('https://gemini.google.com/customize/connectors'),
    document: {
      querySelector: selector => selector === '[aria-label="Create custom app"]' ? create
        : selector.startsWith('customize-card .title-text') ? card : null,
      querySelectorAll: selector => selector.includes('mat-snack-bar-container') ? refusal : [],
    },
    Date: { now: () => { clock += 5_000; return clock; } },
    setTimeout: resolve => resolve(),
  });
  const connect = vm.runInContext(source('../src-tauri/src/connect.js'), context);
  await assert.rejects(connect('open_connectors', {}), /timed out waiting for connectors page/);
  card = {};
  assert.equal((await connect('open_connectors', {})).problem, 'custom_apps_unavailable');
  create = {};
  assert.equal((await connect('open_connectors', {})).problem, undefined);
  refusal = [{ getClientRects: () => [], innerText: 'We had trouble connecting to this server' }];
  await assert.rejects(connect('link_or_save', { name: 'Progravity' }), /timed out waiting for Google account linking/);
  refusal[0].getClientRects = () => [{}];
  assert.equal((await connect('link_or_save', { name: 'Progravity' })).problem, 'custom_app_refused');
});

test('the custom app form is filled whether its credential fields have names (old) or only placeholders (2026-12-19)', async () => {
  for (const shape of ['old', 'new']) {
    let focused = null;
    let expanded = false;
    const rect = { x: 10, y: 20, width: 30, height: 40 };
    const input = (name, placeholder, collapsed) => ({
      value: '', getAttribute: k => (k === 'placeholder' ? placeholder : null),
      name, collapsed, focus() { focused = this; }, select() {},
      // A folded field keeps its place in the page but has no height (2026-12-19).
      getBoundingClientRect() { return this.collapsed && !expanded ? { ...rect, height: 0 } : rect; },
    });
    const url = input('url', 'https://your-app-link.com/mcp', false);
    const id = shape === 'old' ? input('clientId', null, true) : input(null, 'OAuth client ID', true);
    const secret = shape === 'old' ? input('clientSecret', null, true) : input(null, 'OAuth client secret', true);
    const inputs = [url, id, secret];
    const next = { innerText: 'Next', disabled: false, getAttribute: () => null, getBoundingClientRect: () => rect };
    const more = shape === 'old'
      ? { innerText: 'Show more', click() { expanded = true; } }
      : { innerText: 'Additional settings Show more unfold_more', click() { expanded = true; } };
    const dialog = {
      querySelector: s => {
        const m = /^input\[name=(\w+)\]$/.exec(s);
        return m ? (shape === 'old' || m[1] === 'url' ? inputs.find(i => i.name === m[1]) ?? null : null) : null;
      },
      querySelectorAll: s => s === 'input' ? inputs : s === 'label' ? []
        : s === 'button[aria-expanded="false"]' ? (shape === 'new' && !expanded ? [more] : [])
        : s === 'div,button' ? (shape === 'old' ? [more] : []) : s === 'button' ? [next] : [],
    };
    url.closest = () => dialog;
    const context = vm.createContext({
      document: {
        querySelector: s => s === '[aria-label="Create custom app"]' ? { click() {} } : s === 'input[name=url]' ? url : null,
        querySelectorAll: () => [],
        execCommand: (_, __, v) => { focused.value = v; return true; },
      },
      location: new URL('https://gemini.google.com/customize/connectors'),
      Date, setTimeout: resolve => resolve(),
    });
    const connect = vm.runInContext(source('../src-tauri/src/connect.js'), context);
    const result = await connect('fill_form', { url: 'https://relay/mcp', clientId: 'id-1', clientSecret: 'secret-1' });
    assert.equal(JSON.stringify(result), '{"click":[25,40]}', shape); // another realm's objects: compare as JSON
    assert.deepEqual([url.value, id.value, secret.value], ['https://relay/mcp', 'id-1', 'secret-1'], shape);
    assert.ok(expanded, `${shape}: the folded fields were opened`);
  }
});

test('an old entry is removed from the rebuilt connectors page, whose labels carry their icon names', async () => {
  const present = new Set();
  const menu = { innerText: 'delete Delete', click() { dialog.open = true; } };
  const dialog = { open: false, querySelectorAll: s => s === 'button' ? [{ innerText: 'Delete', click() { present.delete(more); dialog.open = false; } }] : [] };
  const more = {
    getAttribute: k => (k === 'aria-label' ? 'More options for Progravity 2' : k === 'aria-expanded' ? 'false' : null),
    closest() { return this; }, scrollIntoView() {}, click() { menu.shown = true; },
  };
  const other = { getAttribute: k => (k === 'aria-label' ? 'More options for Progravity 3' : null) };
  present.add(more);
  const context = vm.createContext({
    document: {
      querySelector: () => null,
      querySelectorAll: s => s === 'customize-card' ? []
        : s === 'button[aria-label]' ? [...present, other]
        : s === '[role=menuitem]' ? (menu.shown ? [menu] : [])
        : s === '[role=dialog],[role=alertdialog]' ? (dialog.open ? [dialog] : []) : [],
      contains: e => e === dialog ? dialog.open : present.has(e),
    },
    location: new URL('https://gemini.google.com/customize/connectors'),
    Date, setTimeout: resolve => resolve(),
  });
  const connect = vm.runInContext(source('../src-tauri/src/connect.js'), context);
  assert.equal((await connect('remove_old', { name: 'Progravity 2' })).removed, 1);
  assert.ok(!present.has(more));
  assert.equal((await connect('remove_old', { name: 'Progravity 2' })).removed, 0, 'Progravity 3 is never touched');
});

test('debug captures are written only when the leak scan is clean', async t => {
  const { leakHits, scrubFrames, writeChecked } = await import('./capture-guard.mjs');
  const { execFileSync } = await import('node:child_process');
  const root = await mkdtemp(join(tmpdir(), 'progravity capture '));
  t.after(() => rm(root, { recursive: true, force: true }));
  const out = join(root, 'out.json');
  const located = '[[\\"Springfield\\",\\"SWML_DESCRIPTION_FROM_YOUR_INTERNET_ADDRESS\\",0,null,\\"x\\"]]';
  assert.equal(leakHits(scrubFrames(located), 'nobody-here').location, 0, 'the location block is removed');
  assert.equal(writeChecked(out, 'reply from someone@example.com', 'nobody-here').written, false);
  await assert.rejects(readFile(out), 'a file with a leak is never written');
  await writeFile(out, 'stale');
  assert.equal(writeChecked(out, 'reply from someone@example.com', 'nobody-here').written, false);
  await assert.rejects(readFile(out), 'an older capture under that name is removed');
  assert.equal(writeChecked(out, '[["wrb.fr","otAQ7b","[]"]]', 'nobody-here').written, true);
  assert.equal(await readFile(out, 'utf8'), '[["wrb.fr","otAQ7b","[]"]]');
  // scrub-frames refuses: before this fix it wrote the file and only then reported the hits.
  const input = join(root, 'frames.txt');
  const shared = join(root, 'shared.txt');
  await writeFile(input, 'ya29.secret-token');
  assert.throws(() => execFileSync(process.execPath, [join(import.meta.dirname, 'scrub-frames.mjs'), input, shared], { stdio: 'pipe' }));
  await assert.rejects(readFile(shared));
});

test('publish-public refuses a different checkout, branch or local files before replacing anything', async () => {
  const { checkTarget } = await import('./publish-public.mjs');
  const remote = 'https://github.com/maliktafheem/progravity.git';
  checkTarget(remote, 'main', '');
  checkTarget('git@github.com:maliktafheem/progravity.git', 'main', '');
  for (const url of [remote + '\n' + remote, remote.replace('.git', '-dev.git')]) {
    assert.throws(() => checkTarget(url, 'main', ''), /repository/);
  }
  assert.throws(() => checkTarget(remote, 'master', ''), /main/);
  for (const status of [' M README.md', '?? draft', '!! local']) {
    assert.throws(() => checkTarget(remote, 'main', status), /clean/);
  }
});

test('publish-public stops if the privacy scan fails', async () => {
  const { personalFiles } = await import('./publish-public.mjs');
  const failure = status => () => { throw Object.assign(new Error('grep failed'), { status }); };
  assert.deepEqual(personalFiles(failure(1)), []);
  assert.throws(() => personalFiles(failure(128)), /grep failed/);
  assert.deepEqual(personalFiles(() => 'file.txt\n'), ['file.txt']);
});

test('publish-public keeps notes, docs and agent files private', async () => {
  const { isPrivate } = await import('./publish-public.mjs');
  for (const p of ['docs/status.md', 'docs', '.claude/skills/x/SKILL.md', 'AGENTS.md', 'CLAUDE.md', '.agents/rules/a.md']) assert.equal(isPrivate(p), true, p);
  for (const p of ['README.md', 'CHANGELOG.md', 'LICENSE', '.github/assets/icon.png', 'src-tauri/src/main.rs', 'docsy/a.md', 'ui/src/docs.ts']) assert.equal(isPrivate(p), false, p);
});

test('publish-public looks for this PC\'s user and home folder in every written form', async () => {
  const { personalNames } = await import('./publish-public.mjs');
  const os = await import('node:os');
  const names = personalNames();
  const pcUser = `${os.hostname()}\\${os.userInfo().username}`;
  for (const n of [pcUser, pcUser.replaceAll('\\', '\\\\'), os.homedir(), os.homedir().replaceAll('\\', '/')]) assert.ok(names.includes(n), n);
});

test('LICENSE is the plain MIT text GitHub detects, and the installer shows it with the notice after it', () => {
  const root = fileURLToPath(new URL('..', import.meta.url));
  const mit = readFileSync(join(root, 'LICENSE'), 'utf8').replaceAll('\r\n', '\n');
  assert.match(mit, /^MIT License\n/);
  assert.ok(mit.trimEnd().endsWith('OTHER DEALINGS IN THE\nSOFTWARE.'), 'nothing after the MIT text, or GitHub reads the licence as Other');
  const installer = readFileSync(join(root, 'src-tauri/assets/installer-license.txt'), 'utf8').replaceAll('\r\n', '\n');
  assert.ok(installer.startsWith(mit.trimEnd()), 'the installer copy starts with LICENSE word for word');
  assert.match(installer, /Before you use Progravity/);
  const conf = JSON.parse(readFileSync(join(root, 'src-tauri/tauri.conf.json'), 'utf8'));
  assert.equal(conf.bundle.licenseFile, 'assets/installer-license.txt');
});
