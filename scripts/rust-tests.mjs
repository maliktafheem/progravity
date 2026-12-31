// Runs the Rust tests in several processes at once: node scripts/rust-tests.mjs [--no-default-features]
// The tests share locks within one process, so there most of them wait for each other. Free workers take the next few
// tests from one list. An isolated rerun helps diagnose a failure but never clears it.
import { execFile, execFileSync } from 'node:child_process';
import { lstatSync, mkdtempSync, readdirSync, rmSync } from 'node:fs';
import { availableParallelism, tmpdir } from 'node:os';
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

/** Where each failed test of a run stopped and why, so that one that passes alone afterwards can still be understood. */
export const failures = output => [...output.matchAll(/^thread '([^']+)'.* panicked at (.+):\r?\n(.*)/gm)].map(([, name, at, why]) => `${name} stopped at ${at} ${why}`);

export function checkResult(failed, flaky) {
  const problems = [];
  if (failed.length) problems.push('Rust tests failed: ' + failed.join(', '));
  if (flaky.length) problems.push('Failed under load and passed alone: ' + flaky.join(', '));
  if (problems.length) throw new Error(problems.join('\n'));
}

// Let Cargo remove only this package's debug products. Dependencies and installers stay put.
function trimBuild(tauriDir) {
  const target = join(tauriDir, 'target');
  const debug = join(target, 'debug');
  if (process.env.CARGO_TARGET_DIR || !lstatSync(target, { throwIfNoEntry: false })?.isDirectory() ||
      !lstatSync(debug, { throwIfNoEntry: false })?.isDirectory()) return;
  let size = 0;
  for (const file of readdirSync(debug, { recursive: true, withFileTypes: true })) {
    if (file.isFile()) size += lstatSync(join(file.parentPath, file.name), { throwIfNoEntry: false })?.size ?? 0;
  }
  if (size < 3 * 1024 ** 3) return;
  console.log(`Debug build is ${(size / 1024 ** 3).toFixed(1)} GiB. Cleaning Progravity debug files.`);
  execFileSync('cargo', ['clean', '--profile', 'dev', '-p', 'progravity', '--target-dir', target], { cwd: tauriDir, stdio: 'inherit' });
}

export async function rustTests(tauriDir, features = [], seeds = process.env.PROGRAVITY_SEEDS) {
  const built = execFileSync('cargo', ['test', '--no-run', '--message-format=json', ...features], { cwd: tauriDir, encoding: 'utf8', maxBuffer: 1 << 28, stdio: ['ignore', 'pipe', 'inherit'] });
  const programs = built.split('\n').filter(line => line.startsWith('{')).map(line => JSON.parse(line))
    .filter(m => m.reason === 'compiler-artifact' && m.profile.test && m.executable).map(m => m.executable);
  if (!programs.length) throw new Error('Cargo built no test program.');
  await withTestTemp(env => runPrograms(programs, { cwd: tauriDir, maxBuffer: 1 << 28,
    env: { ...process.env, ...env, PROGRAVITY_SEEDS: seeds } }));
  trimBuild(tauriDir);
}

export async function withTestTemp(work) {
  // Process-wide test homes and late writes outlive individual fixtures. Remove just
  // this run's tree after every worker exits, even if a test failed.
  const temp = mkdtempSync(join(tmpdir(), 'pg-'));
  try {
    await work({ TEMP: temp, TMP: temp, TMPDIR: temp });
  } finally {
    rmSync(temp, { recursive: true, force: true, maxRetries: 10 });
  }
}

async function runPrograms(programs, options) {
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
  // A release plays several nights in one test. Keep the same deadline for every other batch.
  const [first, last] = (options.env.PROGRAVITY_SEEDS || '1..=1').split('..=').map(Number);
  const timeout = names => names.some(name => name.endsWith('::night_run')) && last > first
    ? Math.min(2 ** 31 - 1, HUNG + 30_000 * (last - first)) : HUNG;
  const work = async () => {
    for (let part; (part = tests.shift());) {
      const { program, names } = part;
      await run(program, ['--exact', ...names], { ...options, timeout: timeout(names) }).catch(error => {
        // A batch that hangs is stopped, and libtest has named the test that runs too long.
        if (error.killed) console.error(`Stopped a batch after ${timeout(names) / 1000} s:\n${(error.stdout ?? '').split(/\r?\n/).filter(line => line.includes('has been running')).join('\n')}`);
        const seed = error.stdout?.match(/^seed \d+, event .*$/gm)?.at(-1);
        if (seed) console.error(seed);
        const failed = failedTests(error.stdout ?? '');
        // A thread that a test started says so on stderr.
        for (const why of failures(`${error.stdout ?? ''}\n${error.stderr ?? ''}`)) console.error(why);
        if (!error.killed && !failed.length) console.error(`A batch ended without a result (${error.code ?? error.signal}): ${(error.stderr ?? '').trim().split(/\r?\n/).slice(-3).join(' | ')}`);
        for (const name of failed.length ? failed : names) suspects.push({ program, name });
      });
    }
  };
  await Promise.all(Array.from({ length: Math.min(8, Math.max(1, availableParallelism() >> 1)) }, work));
  const failed = [], flaky = [];
  for (const { program, name } of suspects) {
    try { await run(program, ['--exact', name], { ...options, timeout: timeout([name]) }); flaky.push(name); }
    catch (error) { failed.push(name); console.error(error.stdout || error.message); }
  }
  console.log(`${count - suspects.length} of ${count} Rust tests passed in ${Math.round((Date.now() - started) / 1000)} s. ${skipped} ignored.`);
  checkResult(failed, flaky);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await rustTests(join(resolve(fileURLToPath(import.meta.url), '../..'), 'src-tauri'), process.argv.slice(2)).catch(error => { console.error(error.message); process.exitCode = 1; });
}
