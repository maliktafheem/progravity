// Copies a code-only snapshot of HEAD into a checkout of the public repository and commits it there.
// The private repository (this one) keeps everything; the public one gets no notes, docs or agent files.
//
//   node scripts/publish-public.mjs <public checkout> [--push]
//
// The checkout must be a Git clone of the public repository. Every file in it is replaced by HEAD's
// files minus PRIVATE, then one commit "Progravity <version>" is made (and pushed with --push).
import { execFileSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { homedir, hostname, userInfo } from 'node:os';

/** Paths that never leave the private repository. */
export const PRIVATE = ['docs', '.claude', '.agents', 'AGENTS.md', 'CLAUDE.md', 'GEMINI.md'];

/** True for a path (with `/` separators) that must not be published. */
export function isPrivate(path) {
  return PRIVATE.some(p => path === p || path.startsWith(`${p}/`));
}

/** This PC's names as they show in command output and paths (`pc\user`, the home folder): never published. */
export function personalNames() {
  // Each as written in output, with `/`, and escaped in source (`\\`).
  return [`${hostname()}\\${userInfo().username}`, homedir()]
    .flatMap(name => [name, name.replaceAll('\\', '/'), name.replaceAll('\\', '\\\\')]);
}

const git = (cwd, ...args) => execFileSync('git', args, { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] });

function main() {
  const [target, flag] = process.argv.slice(2);
  if (!target) throw new Error('Usage: node scripts/publish-public.mjs <public checkout> [--push]');
  const root = resolve(import.meta.dirname, '..');
  const out = resolve(target);
  if (out === root) throw new Error('The public checkout must be another folder.');
  if (!existsSync(join(out, '.git'))) throw new Error(`${out} is not a Git checkout of the public repository.`);
  if (git(root, 'status', '--porcelain').trim()) throw new Error('Commit or stash your changes first: only HEAD is published.');

  for (const name of readdirSync(out)) if (name !== '.git') rmSync(join(out, name), { recursive: true, force: true });
  // git archive writes exactly HEAD's bytes; tar unpacks them into the public checkout.
  const exclude = PRIVATE.map(p => `:(exclude)${p}`);
  const tar = execFileSync('git', ['archive', '--format=tar', 'HEAD', '--', '.', ...exclude], { cwd: root, maxBuffer: 1 << 30 });
  execFileSync('tar', ['-x', '-f', '-'], { cwd: out, input: tar }); // run inside: Git Bash's tar misreads C:\ paths

  git(out, 'add', '-A');
  const leaked = git(out, 'ls-files', '-z').split('\0').filter(Boolean).filter(isPrivate);
  if (leaked.length) throw new Error(`Private paths in the public checkout, nothing committed: ${leaked.join(', ')}`);
  const found = personalNames().flatMap(name => {
    try { return git(out, 'grep', '-I', '-i', '-F', '-l', '-e', name).split('\n').filter(Boolean); } catch { return []; } // exit 1: no match
  });
  if (found.length) throw new Error(`This PC's user or folder names are in the snapshot, nothing committed: ${[...new Set(found)].join(', ')}`);
  const version = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8')).version;
  if (!git(out, 'status', '--porcelain').trim()) { console.log('The public checkout already matches HEAD.'); return; }
  git(out, 'commit', '-q', '-m', `Progravity ${version}`);
  console.log(`Committed Progravity ${version} in ${out}.`);
  if (flag === '--push') { git(out, 'push', '-q'); console.log('Pushed.'); }
}

if (process.argv[1] && resolve(process.argv[1]) === resolve(import.meta.filename)) main();
