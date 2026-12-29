// Generates Windows Package Manager (WinGet) multi-file manifests for a Progravity release.
// Usage: node scripts/winget-manifest.mjs <version> <installer-sha256> <output-dir>
import { mkdir, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { installerName, releases } from './updater-check.mjs';

export const PACKAGE_ID = 'MalikTafheem.Progravity';
export const MANIFEST_VERSION = '1.9.0';

export function buildWingetManifests(version, sha256) {
  if (!/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(version)) {
    throw new Error(`Invalid version: ${version}`);
  }
  const hash = String(sha256 || '').trim().toUpperCase();
  if (!/^[0-9A-F]{64}$/.test(hash)) {
    throw new Error('WinGet manifest requires a 64-character SHA-256 hex digest.');
  }
  const installerUrl = `${releases}/v${version}/${installerName(version)}`;
  const releaseUrl = `https://github.com/maliktafheem/progravity/releases/tag/v${version}`;

  const versionYaml = [
    '# yaml-language-server: $schema=https://aka.ms/winget-manifest.version.1.9.0.schema.json',
    `PackageIdentifier: ${PACKAGE_ID}`,
    `PackageVersion: ${version}`,
    'DefaultLocale: en-US',
    'ManifestType: version',
    `ManifestVersion: ${MANIFEST_VERSION}`,
    '',
  ].join('\n');

  const installerYaml = [
    '# yaml-language-server: $schema=https://aka.ms/winget-manifest.installer.1.9.0.schema.json',
    `PackageIdentifier: ${PACKAGE_ID}`,
    `PackageVersion: ${version}`,
    'InstallerLocale: en-US',
    'InstallerType: nullsoft',
    'Scope: user',
    'InstallModes:',
    '  - interactive',
    '  - silent',
    'UpgradeBehavior: install',
    'Installers:',
    '  - Architecture: x64',
    `    InstallerUrl: ${installerUrl}`,
    `    InstallerSha256: ${hash}`,
    'ManifestType: installer',
    `ManifestVersion: ${MANIFEST_VERSION}`,
    '',
  ].join('\n');

  const localeYaml = [
    '# yaml-language-server: $schema=https://aka.ms/winget-manifest.defaultLocale.1.9.0.schema.json',
    `PackageIdentifier: ${PACKAGE_ID}`,
    `PackageVersion: ${version}`,
    'PackageLocale: en-US',
    'Publisher: Progravity',
    'PublisherUrl: https://github.com/maliktafheem/progravity',
    'PublisherSupportUrl: https://github.com/maliktafheem/progravity/issues',
    'PackageName: Progravity',
    'PackageUrl: https://github.com/maliktafheem/progravity',
    'License: MIT',
    'LicenseUrl: https://github.com/maliktafheem/progravity/blob/main/LICENSE',
    'ShortDescription: Desktop coding agent powered by Gemini with local project tools.',
    `ReleaseNotesUrl: ${releaseUrl}`,
    'ManifestType: defaultLocale',
    `ManifestVersion: ${MANIFEST_VERSION}`,
    '',
  ].join('\n');

  return {
    [`${PACKAGE_ID}.yaml`]: versionYaml,
    [`${PACKAGE_ID}.installer.yaml`]: installerYaml,
    [`${PACKAGE_ID}.locale.en-US.yaml`]: localeYaml,
  };
}

export async function writeWingetManifests(version, sha256, outDir) {
  const files = buildWingetManifests(version, sha256);
  const dir = resolve(outDir);
  await mkdir(dir, { recursive: true });
  for (const [name, content] of Object.entries(files)) {
    await writeFile(join(dir, name), content, 'utf8');
  }
  return Object.keys(files).map(name => join(dir, name));
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const [version, sha256, outDir] = process.argv.slice(2);
  if (!version || !sha256 || !outDir) {
    console.error('Usage: node scripts/winget-manifest.mjs <version> <installer-sha256> <output-dir>');
    process.exit(1);
  }
  const written = await writeWingetManifests(version, sha256, outDir);
  console.log(`Wrote ${written.length} WinGet manifests to ${resolve(outDir)}`);
}
