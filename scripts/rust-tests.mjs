// Runs the Rust tests in several processes at once: node scripts/rust-tests.mjs [--no-default-features]
// The tests share locks within one process, so there most of them wait for each other. Free workers take the next few
// tests from one list, so a slow one never holds up the rest. A test that fails runs again alone, because some of them
// measure time, and counts as failed only when it fails there too.
import { execFile, execFileSync } from 'node:child_process';
import { availableParallelism } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const run = promisify(execFile);
const FEW = 12;
/** No batch takes this long unless a test in it hangs. */
const HUNG = 5 * 60_000;

/** The names in a test program's `--list --format terse`. */
export const testNames = (list, ignored = new Set()) => list.split(/\r?\n/).filter(line => line.endsWith(': test'))
  .map(line => line.slice(0, -': test'.length)).filter(name => !ignored.has(name));

/** The names a run says failed; none when it ended without a result (a crash), which is a failure of its own. */
export const failedTests = output => [...output.matchAll(/^test (\S+)(?: - should panic)? \.\.\. FAILED$/gm)].map(m => m[1]);

export async function rustTests(tauriDir, features = []) {
  const built = execFileSync('cargo', ['test', '--no-run', '--message-format=json', ...features], { cwd: tauriDir, encoding: 'utf8', maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 'inherit'] });
  const programs = built.split('\n').filter(line => line.startsWith('{')).map(line => JSON.parse(line))
    .filter(m => m.reason === 'compiler-artifact' && m.profile.test && m.executable).map(m => m.executable);
  if (!programs.length) throw new Error('Cargo built no test program.');
  const options = { cwd: tauriDir, maxBuffer: 1 << 28 };
  const tests = [];
  let skipped = 0;
  for (const program of programs) {
    const list = ['--list', '--format', 'terse'];
    const ignored = new Set(testNames((await run(program, [...list, '--ignored'], options)).stdout));
    skipped += ignored.size;
    const names = testNames((await run(program, list, options)).stdout, ignored);
    for (let i = 0; i < names.length; i += FEW) tests.push({ program, names: names.slice(i, i + FEW) });
  }
  const started = Date.now(), suspects = [];
  const count = tests.reduce((n, t) => n + t.names.length, 0);
  const work = async () => {
    for (let part; (part = tests.shift());) {
      const { program, names } = part;
      await run(program, ['--exact', ...names], { ...options, timeout: HUNG }).catch(error => {
        // A batch that hangs is stopped, and libtest has named the test that runs too long.
        if (error.killed) console.error(`Stopped a batch after ${HUNG / 1000} s:\n${(error.stdout ?? '').split(/\r?\n/).filter(line => line.includes('has been running')).join('\n')}`);
        const failed = failedTests(error.stdout ?? '');
        for (const name of failed.length ? failed : names) suspects.push({ program, name });
      });
    }
  };
  await Promise.all(Array.from({ length: Math.min(8, Math.max(1, availableParallelism() >> 1)) }, work));
  const failed = [];
  for (const { program, name } of suspects) {
    try { await run(program, ['--exact', name], { ...options, timeout: HUNG }); console.log(`${name} failed beside others and passed alone.`); }
    catch (error) { failed.push(name); console.error(error.stdout || error.message); }
  }
  console.log(`${count - failed.length} of ${count} Rust tests passed in ${Math.round((Date.now() - started) / 1000)} s. ${skipped} ignored.`);
  if (failed.length) throw new Error(`Rust tests failed: ${failed.join(', ')}`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await rustTests(join(resolve(fileURLToPath(import.meta.url), '../..'), 'src-tauri'), process.argv.slice(2)).catch(error => { console.error(error.message); process.exitCode = 1; });
}
