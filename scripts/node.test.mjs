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
    fetch: async () => ({ ok: true, json: async () => [{ type: 'page', url: 'https://example.com/' }] }),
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
  let signedIn = true;
  const link = 'https://accounts.google.com/ServiceLogin';
  const document = { querySelector: selector => {
    if (selector === 'rich-textarea') return {};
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
  context.location = new URL(link);
  assert.equal((await ready('ready', {})).googleAccounts, true);
  context.location = new URL('https://www.google.com/sorry/index');
  assert.equal((await ready('ready', {})).robotCheck, true);
});

test('smoke clicks Stop at the quiet cutoff or total cap', async () => {
  const script = smoke();
  for (const [hasStep, elapsed, reason] of [[false, 1, 'no activity'], [true, 300, 'total time limit']]) {
    let now = 0, stopped = 0;
    const state = { conn: 'connected', perm: 'ask', running: null, attachments: [] };
    const ui = vm.createContext({
      progravity: { state: () => state, setPerm() {}, newChat() {}, setDraft() {} },
      document: {
        querySelector(selector) {
          if (selector === '[data-conn]') return { dataset: { conn: 'ok' } };
          if (selector.includes('aria-label="Send"')) return { click() { state.running = 1; } };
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
      setTimeout(done, ms) { now += ms; done(); },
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
        : selector === 'customize-card .title-text' ? card : null,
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

test('publish-public keeps notes, docs and agent files private', async () => {
  const { isPrivate } = await import('./publish-public.mjs');
  for (const p of ['docs/status.md', 'docs', '.claude/skills/x/SKILL.md', 'AGENTS.md', 'CLAUDE.md', '.agents/rules/a.md']) assert.equal(isPrivate(p), true, p);
  for (const p of ['README.md', 'CHANGELOG.md', 'LICENSE', '.github/assets/icon.png', 'src-tauri/src/main.rs', 'docsy/a.md', 'ui/src/docs.ts']) assert.equal(isPrivate(p), false, p);
});
