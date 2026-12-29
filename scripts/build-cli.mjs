// Build the companion progravity-cli.exe binary on Windows, sign it when code signing is
// configured, and copy it to src-tauri/assets/ so Tauri bundles it right beside progravity.exe.
import { execFileSync, execSync } from 'node:child_process';
import { copyFileSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

if (process.platform !== 'win32') {
  process.exit(0);
}

const root = fileURLToPath(new URL('../', import.meta.url));
const tauriDir = join(root, 'src-tauri');
const assetsDir = join(tauriDir, 'assets');
const targetDir = process.env.CARGO_TARGET_DIR || join(tauriDir, 'target');

execFileSync(
  'cargo',
  ['build', '--release', '--locked', '--no-default-features', '--bin', 'progravity-cli'],
  { cwd: tauriDir, stdio: 'inherit' },
);

mkdirSync(assetsDir, { recursive: true });
const out = join(assetsDir, 'progravity-cli.exe');
copyFileSync(join(targetDir, 'release', 'progravity-cli.exe'), out);

const signCmd = process.env.PROGRAVITY_SIGN_COMMAND?.trim();
const thumbprint = process.env.PROGRAVITY_SIGN_THUMBPRINT?.trim();
const tsUrl = process.env.PROGRAVITY_SIGN_TIMESTAMP_URL?.trim();
if (signCmd && signCmd.includes('%1')) {
  execSync(signCmd.replaceAll('%1', `"${out}"`), { cwd: root, stdio: 'inherit' });
} else if (thumbprint && tsUrl) {
  execFileSync(
    'signtool.exe',
    ['sign', '/sha1', thumbprint, '/fd', 'SHA256', '/tr', tsUrl, '/td', 'SHA256', out],
    { cwd: root, stdio: 'inherit' },
  );
}
