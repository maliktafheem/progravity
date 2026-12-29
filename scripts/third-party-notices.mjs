import { execFileSync } from 'node:child_process';
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const assets = join(root, 'src-tauri', 'assets');
const ui = join(root, 'ui');
const read = file => readFileSync(file, 'utf8').trim().replaceAll('\r\n', '\n');
const json = file => JSON.parse(read(file));
const known = new Set([
  '0BSD', 'Apache-2.0', 'BSD-3-Clause', 'BSL-1.0', 'CC0-1.0', 'CPL-1.0', 'ISC', 'MIT',
  'MIT-0', 'MPL-2.0', 'Unicode-3.0', 'Unlicense', 'Zlib',
]);

function checkedLicense(license, name) {
  // Some older Cargo manifests use a slash for SPDX OR.
  const ids = license?.replace(/[()]/g, '').split(/\s+|\//).filter(Boolean);
  if (!ids?.length || !ids.some(id => known.has(id)) ||
      ids.some(id => !known.has(id) && id !== 'AND' && id !== 'OR')) {
    throw new Error(`Unknown licence for ${name}: ${license ?? 'missing'}`);
  }
  return license;
}

function legalFiles(directory) {
  return readdirSync(directory, { withFileTypes: true })
    .filter(entry => entry.isFile() && /^(?:licen[cs]e|copying|notice|copyright|third-party-licen[cs]e)(?:[._-]|$)/i.test(entry.name))
    .map(entry => join(directory, entry.name)).sort();
}

const metadata = JSON.parse(execFileSync('cargo', [
  'metadata', '--locked', '--format-version', '1', '--filter-platform', 'x86_64-pc-windows-msvc',
  '--no-default-features', '--features', 'tauri/custom-protocol', '--manifest-path', 'src-tauri/Cargo.toml',
], { cwd: root, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 }));
const nodes = new Map(metadata.resolve.nodes.map(node => [node.id, node]));
const runtime = new Set([metadata.resolve.root]);
for (const id of runtime) {
  for (const dep of nodes.get(id).deps) {
    if (dep.dep_kinds.some(kind => kind.kind === null)) runtime.add(dep.pkg);
  }
}
runtime.delete(metadata.resolve.root);
// `cargo metadata` unifies features across platforms, so a feature only the Linux port enables
// (reqwest's webpki-roots) pulls in crates the Windows exe never builds. `cargo tree` resolves
// features for the Windows target alone: keep only the crates it lists.
const shipped = new Set(execFileSync('cargo', [
  'tree', '--locked', '-e', 'normal', '--target', 'x86_64-pc-windows-msvc', '--no-default-features', '-F', 'tauri/custom-protocol',
  '--prefix', 'none', '-f', '{p}', '--manifest-path', 'src-tauri/Cargo.toml',
], { cwd: root, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 }).split('\n')
  .map(line => /^(\S+) v(\S+)/.exec(line.trim())).filter(Boolean).map(([, name, version]) => `${name}@${version}`));
const crates = metadata.packages.filter(pkg => runtime.has(pkg.id) && shipped.has(`${pkg.name}@${pkg.version}`));
if (crates.length < 100) throw new Error(`Only ${crates.length} Rust crates found for the Windows build`);
const crateDir = name => dirname(crates.find(pkg => pkg.name === name).manifest_path);

// These exact crate archives omit their project's license file.
const omitted = {
  'alloc-stdlib@0.3.0': join(crateDir('alloc-no-stdlib'), 'LICENSE'),
  // The LICENSE of github.com/tmke8/math-core at tag v0.9.1 (commit 9678390), both crates.
  'math-core@0.9.1': join(assets, 'math-core-LICENSE.txt'),
  'math-core-renderer-internal@0.9.1': join(assets, 'math-core-LICENSE.txt'),
  'rquickjs-core@0.15.0': join(crateDir('rquickjs'), 'LICENSE'),
  'selectors@0.41.0': join(crateDir('cssparser'), 'LICENSE'),
  'webview2-com@0.39.1': join(assets, 'webview2-rs-LICENSE.txt'),
  'webview2-com-macros@0.8.1': join(assets, 'webview2-rs-LICENSE.txt'),
  'webview2-com-sys@0.39.1': join(assets, 'webview2-rs-LICENSE.txt'),
};
for (const key of Object.keys(omitted)) {
  if (!shipped.has(key)) {
    throw new Error(`Stale omitted-license entry in scripts/third-party-notices.mjs: ${key} is not in Cargo.lock`);
  }
}

const lock = json(join(ui, 'package-lock.json')).packages;
const npm = json(join(ui, 'dist', '.vite', 'licenses.json'));
if (!npm.length) throw new Error('Vite reported no UI packages');
// Vite reports JS modules. Tailwind supplies CSS, and Rolldown emits a virtual JS runtime.
for (const name of ['tailwindcss', 'rolldown']) {
  const pkg = lock[`node_modules/${name}`];
  npm.push({ name, version: pkg.version, identifier: pkg.license });
}

const sections = ['Progravity third-party notices (Windows x64)'];
const texts = new Map();
function component(name, license, source, files) {
  checkedLicense(license, name);
  if (!files.length) throw new Error(`No licence text for ${name}`);
  const refs = files.map(file => {
    const text = read(file);
    if (!text) throw new Error(`Empty licence text for ${name}`);
    if (!texts.has(text)) texts.set(text, texts.size + 1);
    return texts.get(text);
  });
  sections.push(`${name} — ${license}\n${source}\nLicence and notice texts: ${[...new Set(refs)].join(', ')}`);
}

sections.push('RUST DEPENDENCIES', 'Exact source versions are available at the linked crate pages, including MPL-covered files.');
for (const pkg of crates) {
  const directory = dirname(pkg.manifest_path);
  const name = `${pkg.name}@${pkg.version}`;
  const files = legalFiles(directory);
  if (pkg.license_file) files.push(join(directory, pkg.license_file));
  if (omitted[name]) files.push(omitted[name]);
  // The binding carries the engine's own source.
  if (pkg.name === 'rquickjs-sys') files.push(join(crateDir('rquickjs'), 'LICENSE'), join(directory, 'quickjs', 'LICENSE'));
  component(name, pkg.license, `https://crates.io/crates/${pkg.name}/${pkg.version}`, files);
}

sections.push('UI DEPENDENCIES');
for (const { name, version, identifier } of npm.sort((a, b) => a.name.localeCompare(b.name, 'en'))) {
  const suffix = `node_modules/${name}`;
  const entry = Object.keys(lock).find(key =>
    (key === suffix || key.endsWith(`/${suffix}`)) && lock[key].version === version);
  if (!entry || lock[entry].license !== identifier) throw new Error(`Licence or version mismatch in npm lockfile for ${name}@${version}`);
  component(`${name}@${version}`, identifier, `https://www.npmjs.com/package/${name}/v/${version}`, legalFiles(join(ui, entry)));
}

sections.push('OTHER COMPONENTS');
const { version } = json(join(assets, 'cloudflared.json'));
component(`cloudflared@${version}`, 'Apache-2.0',
  `https://github.com/cloudflare/cloudflared/releases/tag/${version}`, [join(assets, 'cloudflared-LICENSE.txt')]);
component('Microsoft Edge WebView2 SDK loader@1.0.3800.47', 'BSD-3-Clause',
  'https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47',
  ['webview2-sdk-LICENSE.txt', 'webview2-sdk-NOTICE.txt'].map(file => join(assets, file)));
component('NSIS@3.13 installer engine and LZMA compression', 'Zlib AND CPL-1.0',
  'https://sourceforge.net/projects/nsis/files/NSIS%203/3.13/ (source and license)',
  [join(assets, 'nsis-LICENSE.txt')]);
component('nsis_tauri_utils@0.6.1', 'MIT',
  'https://github.com/tauri-apps/nsis-tauri-utils',
  [join(assets, 'nsis-tauri-utils-LICENSE-MIT.txt')]);
sections.push(
  'Microsoft Edge WebView2 Evergreen Runtime — Microsoft Software License Terms\n' +
  'The installer downloads the Microsoft bootstrapper when the shared runtime is absent. ' +
  'The runtime is obtained and serviced by Microsoft under the terms accompanying it.\n' +
  'https://developer.microsoft.com/microsoft-edge/webview2/#download-section',
  'Google Gemma 4 tokenizer — see gemma4-NOTICE.txt and gemma4-LICENSE.txt in this directory.',
  'LICENCE AND NOTICE TEXTS',
);
for (const [text, id] of texts) sections.push(`[${id}]\n${text}`);
writeFileSync(join(assets, 'THIRD-PARTY-NOTICES.txt'), `${sections.join('\n\n')}\n`);
console.log(`Generated notices for ${crates.length} Rust dependencies and ${npm.length} UI packages`);
