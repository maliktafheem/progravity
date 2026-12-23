// Keeps a release's source, its installer and its public tag the same thing: which commit an
// installer was built from, and whether the public snapshot holds exactly that commit's files.
import { createHash } from 'node:crypto';
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { isPrivate } from './publish-public.mjs';

/** Written beside the installer after a build. */
export const recordName = 'built-from.json';

/** The files of a commit that are published: path to blob ID. */
export function publicFiles(git, commit) {
  return new Map(git('ls-tree', '-r', '-z', commit).split('\0').filter(Boolean).map(line => {
    const tab = line.indexOf('\t');
    return [line.slice(tab + 1), line.slice(0, tab).split(' ')[2]];
  }).filter(([path]) => !isPrivate(path)));
}

function differences(a, b) {
  const paths = [...new Set([...a.keys(), ...b.keys()])].filter(path => a.get(path) !== b.get(path)).sort();
  return paths.slice(0, 5).join(', ') + (paths.length > 5 ? ` and ${paths.length - 5} more` : '');
}

/**
 * The public commit's files, as GitHub's recursive tree lists them, must be HEAD's published files.
 * The commit's message alone does not say so: a fix may land after the snapshot was made.
 */
export function checkSnapshotFiles(git, { tree, truncated }) {
  if (truncated) throw new Error('GitHub did not list the whole public snapshot, so it cannot be compared.');
  const published = new Map(tree.filter(entry => entry.type !== 'tree').map(entry => [entry.path, entry.sha]));
  const different = differences(publicFiles(git, 'HEAD'), published);
  if (different) {
    throw new Error(`The public snapshot is not HEAD's source: ${different}. ` +
      'Run node scripts/publish-public.mjs <checkout> --push again.');
  }
}

const sha256 = async file => createHash('sha256').update(await readFile(file)).digest('hex');

export async function recordBuild(directory, installer, commit) {
  await writeFile(join(directory, recordName), JSON.stringify({ commit, sha256: await sha256(join(directory, installer)) }) + '\n');
}

/** The installer must be the file with this SHA-256, built from the source that HEAD publishes. */
export async function checkBuilt(git, directory, installer, expected) {
  const missing = message => error => {
    if (error.code === 'ENOENT') throw new Error(message);
    throw error;
  };
  const found = await sha256(join(directory, installer)).catch(missing(`There is no built ${installer}.`));
  if (found !== expected) throw new Error(`${installer} is not the tested installer: its SHA-256 is ${found}.`);
  const record = JSON.parse(await readFile(join(directory, recordName), 'utf8')
    .catch(missing(`No ${recordName} says which source ${installer} was built from. Build it again.`)));
  if (record.sha256 !== found) throw new Error(`${recordName} belongs to another build of ${installer}. Build it again.`);
  const different = differences(publicFiles(git, record.commit), publicFiles(git, 'HEAD'));
  if (different) throw new Error(`The source changed since ${installer} was built: ${different}. Build and test it again.`);
}
