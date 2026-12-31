// Copies a code-only snapshot of HEAD into a checkout of the public repository and commits it there.
// The private repository (this one) keeps everything; the public one gets no notes, docs or agent files.
//
//   node scripts/publish-public.mjs <public checkout> [--push]
//
// The checkout must be a Git clone of the public repository. Every file in it is replaced by HEAD's
// files minus PRIVATE, then one commit "Progravity <version>" is made (and pushed with --push).
import { repository } from './release-manifest.mjs';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { homedir, hostname, userInfo } from 'node:os';

/** Paths that never leave the private repository. */
export const PRIVATE = ['docs', '.claude', '.agents', 'AGENTS.md', 'CLAUDE.md', 'GEMINI.md'];

/** True for a path (with `/` separators) that must not be published. */
export function isPrivate(path) {
  return PRIVATE.some(p => path === p || path.startsWith(`${p}/`));
}

/** An owner's dated decision or quoted words, a decision record's number, or the private repo name. */
const REMARKS = [
  /\bowner(?:'s)?\b[^.;()]{0,40}\b20\d\d-\d\d-\d\d\b/i,
  /\bowner(?:'s)?\b[^.;()"“]{0,30}\b(?:ask(?:s|ed)|sa(?:ys|id)|wants?|wrote|words|rule|decision)\b[^.;()"“]{0,20}["“]/i,
  /\bADR[ -]?\d{4}\b/,
  /\bprogravity-dev\b/i,
];

/** Sample text whose tokens Google counted: rewording it would make the counts wrong. */
const MEASURED = 'src-tauri/src/tokens_fixture.json';

/**
 * Every `file:line` of the published files with such a remark, or with the name of a private document
 * that its reader cannot open. A comment there says the reason itself. `read` gives a file's text.
 */
export function privateRemarks(paths, read) {
  // Instruction files (AGENTS.md) and README.md are also names in the app and in users' projects.
  const documents = new Set(paths.filter(path => path.startsWith('docs/') && /\.(?:md|html|txt)$/.test(path))
    .map(path => path.split('/').at(-1)).filter(name => name !== 'README.md'));
  return paths.filter(path => !isPrivate(path) && path !== MEASURED).flatMap(path => {
    const text = read(path);
    if (text.includes('\0')) return []; // An image or another binary file.
    // Comment lines join up, at the same length: a remark may wrap, and its place still gives its line.
    const joined = text.replace(/\r?\n[ \t]*(?:\/\/[/!]?|\*|#)?/g, wrap => ' '.repeat(wrap.length));
    const places = REMARKS.flatMap(remark => [...joined.matchAll(new RegExp(remark, `${remark.flags}g`))])
      .concat([...joined.matchAll(/[\w.-]+\.(?:md|html|txt)\b/g)].filter(([name]) => documents.has(name)));
    return [...new Set(places.map(place => text.slice(0, place.index).split('\n').length))]
      .sort((a, b) => a - b).map(line => `${path}:${line}`);
  });
}

/** This PC's names as they show in command output and paths (`pc\user`, the home folder): never published. */
export function personalNames() {
  // Each as written in output, with `/`, and escaped in source (`\\`).
  return [`${hostname()}\\${userInfo().username}`, homedir()]
    .flatMap(name => [name, name.replaceAll('\\', '/'), name.replaceAll('\\', '\\\\')]);
}

const git = (cwd, ...args) => execFileSync('git', args, { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'] });

export function checkIdentity(out) {
  for (const role of ['GIT_AUTHOR_IDENT', 'GIT_COMMITTER_IDENT']) {
    const ident = execFileSync('git', ['var', role], { cwd: out, stdio: 'pipe', encoding: 'utf8' });
    if (!/<[^<>\s@]+@users\.noreply\.github\.com> \d+ [+-]\d{4}\s*$/i.test(ident)) {
      throw new Error(role + ' needs a GitHub noreply address.');
    }
  }
}

// Exact existing fixtures, a licence attribution and the public key used by the page.
// Pin by file and digest so the exceptions cannot admit a second address or key.
const samples = new Map([
  ['src-tauri/assets/nsis-LICENSE.txt', ['4bafcb8c075f0e3a']],
  ['src-tauri/src/hollow.js', ['f7329cb1ebbee3a0']],
  ['scripts/node.test.mjs', ['f3f06504172d753e', 'ea4da3ab4c72d7d8', '549ba622b66db142']],
  ['src-tauri/src/gemini/protocol.rs', ['a5fc7ad8b2983e15']],
  ['src-tauri/src/git/prs/tests.rs', ['5ee7f232e24bafb4', 'ab448de0a9f81cbc']],
  ['src-tauri/src/shell.rs', ['3021d90eb9437b2d']],
  ['src-tauri/src/shell/watch.rs', ['3021d90eb9437b2d']],
]);
const sensitive = /(?<![\\\w.+%-])[\w.+%-]+@[\w.-]+\.[a-zA-Z]{2,}\b|(?:AIza|ya29\.|ghp_|github_pat_)[\w-]+|-----BEGIN [A-Z ]*PRIVATE KEY-----|untrusted comment: (?:minisign |tauri )?(?:encrypted )?secret key/gu;

export function privateContent(out, terms) {
  const found = [];
  const files = git(out, 'ls-files', '--stage', '-z').split('\0').filter(Boolean).map(row => {
    const [_, hash, path] = /^\d+ (\w+) 0\t(.*)$/s.exec(row);
    return { hash, path };
  }).filter(({ path }) => !isPrivate(path));
  // Scan exactly what would be committed, including changes made by Git's clean filters.
  const batch = execFileSync('git', ['cat-file', '--batch'], { cwd: out, input: files.map(f => f.hash + '\n').join(''), maxBuffer: 1 << 28 });
  let at = 0;
  for (const { hash, path } of files) {
    const end = batch.indexOf(10, at);
    const header = batch.toString('ascii', at, end).split(' ');
    if (header[0] !== hash || header[1] !== 'blob') throw new Error('Could not check ' + path);
    at = end + 2 + Number(header[2]);
    const text = batch.toString('utf8', end + 1, at - 1);
    if (text.includes('\0')) continue;
    for (const [i, line] of text.split('\n').entries()) {
      const match = [...line.matchAll(sensitive)].some(([value]) => {
        if (/@(?:[\w-]+\.)*(?:example\.(?:org|net|com)|test|example|invalid)$/i.test(value) ||
            /@users\.noreply\.github\.com$/i.test(value) || /^git@(?:ssh\.)?github\.com$/i.test(value)) return false;
        return !samples.get(path)?.includes(createHash('sha256').update(value).digest('hex').slice(0, 16));
      });
      if (match || terms.some(term => line.toLowerCase().includes(term))) found.push(path + ':' + (i + 1));
    }
  }
  return found;
}

export function checkTarget(remote, branch, status) {
  const url = remote.trim().replace(/\/$/, '').replace(/\.git$/, '');
  if (![`https://github.com/${repository}`, `git@github.com:${repository}`, `ssh://git@github.com/${repository}`].includes(url)) {
    throw new Error(`Expected the public repository ${repository} as origin.`);
  }
  if (branch.trim() !== 'main') throw new Error('Switch the public checkout to main first.');
  if (status.trim()) throw new Error('Use a clean public checkout without untracked or ignored files.');
}

export function personalFiles(grep) {
  return [...new Set(personalNames().flatMap(name => {
    try { return grep(name).split('\n').filter(Boolean); }
    catch (error) {
      if (error.status === 1) return []; // No match.
      throw error;
    }
  }))];
}

/** Anything but the checkout and --push is refused: a mistyped flag must not replace and commit files. */
export function parseArgs([target, ...flags]) {
  if (!target || target.startsWith('-') || flags.length > 1 || (flags.length && flags[0] !== '--push')) {
    throw new Error('Usage: node scripts/publish-public.mjs <public checkout> [--push]');
  }
  return { target, push: flags.length === 1 };
}

function main() {
  const { target, push } = parseArgs(process.argv.slice(2));
  const root = resolve(import.meta.dirname, '..');
  const out = resolve(target);
  if (out === root) throw new Error('The public checkout must be another folder.');
  if (!existsSync(join(out, '.git'))) throw new Error(`${out} is not a Git checkout of the public repository.`);
  if (git(root, 'status', '--porcelain').trim()) throw new Error('Commit or stash your changes first: only HEAD is published.');
  const remarks = privateRemarks(git(root, 'ls-files', '-z').split('\0').filter(Boolean), path => readFileSync(join(root, path), 'utf8'));
  if (remarks.length) throw new Error(`Private remarks or documents are named here, nothing published: ${remarks.join(', ')}`);

  checkTarget(git(out, 'remote', 'get-url', '--push', '--all', 'origin'), git(out, 'branch', '--show-current'),
    git(out, 'status', '--porcelain', '--ignored', '--untracked-files=normal'));
  checkIdentity(out);
  const terms = readFileSync(join(root, 'docs/private-terms.list'), 'utf8').toLowerCase().split(/\r?\n/).map(s => s.trim()).filter(Boolean);
  for (const name of readdirSync(out)) if (name !== '.git') rmSync(join(out, name), { recursive: true, force: true });
  // git archive writes exactly HEAD's bytes; tar unpacks them into the public checkout.
  const exclude = PRIVATE.map(p => `:(exclude)${p}`);
  const tar = execFileSync('git', ['archive', '--format=tar', 'HEAD', '--', '.', ...exclude], { cwd: root, maxBuffer: 1 << 30 });
  execFileSync('tar', ['-x', '-f', '-'], { cwd: out, input: tar }); // run inside: Git Bash's tar misreads C:\ paths

  git(out, 'add', '-A');
  const content = privateContent(out, terms);
  if (content.length) throw new Error('Review private content at ' + content.join(', '));
  for (const path of git(out, 'diff', '--cached', '--name-only', '-z').split('\0')) {
    if (/\.(?:png|jpe?g|gif|webp|bmp|ico|svg|avif)$/i.test(path)) console.log('Review image: ' + path);
  }
  const leaked = git(out, 'ls-files', '-z').split('\0').filter(Boolean).filter(isPrivate);
  if (leaked.length) throw new Error(`Private paths in the public checkout, nothing committed: ${leaked.join(', ')}`);
  const found = personalFiles(name => git(out, 'grep', '--cached', '-I', '-i', '-F', '-l', '-e', name));
  if (found.length) throw new Error(`This PC's user or folder names are in the snapshot, nothing committed: ${found.join(', ')}`);
  const version = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8')).version;
  if (git(out, 'status', '--porcelain').trim()) {
    git(out, 'commit', '-q', '-m', `Progravity ${version}`);
    console.log(`Committed Progravity ${version} in ${out}.`);
  } else console.log('The public checkout already matches HEAD.');
  if (push) { git(out, 'push', '-q', 'origin', 'HEAD:refs/heads/main'); console.log('Pushed.'); }
}

if (process.argv[1] && resolve(process.argv[1]) === resolve(import.meta.filename)) main();
