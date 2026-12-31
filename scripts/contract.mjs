// The commands and events between the Rust core and the UI are written by hand on both sides
// (`#[tauri::command]` functions and `emit` calls; `Commands` and `Events` in ui/src/tauri.ts), so
// a renamed command, argument or event compiles on both and fails only in the running app. This
// reads both sides and lists what does not agree. node.test.mjs runs it on the repository.
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

/** In the core only, on purpose. */
const CORE_ONLY = new Map([
  ['attach_paste', 'takes raw bytes, so the bridge calls it by itself (`paste`)'],
  ['gemini_chats_delete_all', 'a developer tool with no button'],
  ['chat-withdrawn', 'for the local bridge, which hears every event'],
]);

/** Each character outside "text" with how many brackets are open after it. */
function* walk(text, start = 0) {
  let depth = 0;
  for (let i = start; i < text.length; i++) {
    if (text[i] === '"') { while (++i < text.length && text[i] !== '"') if (text[i] === '\\') i++; continue; }
    if ('([{<'.includes(text[i])) depth++;
    // Not the arrow of a function type.
    else if (')]}'.includes(text[i]) || (text[i] === '>' && !'=-'.includes(text[i - 1]))) depth--;
    yield [i, depth];
  }
}

/** The text from just after an opening bracket to the one that closes it. */
function inside(text, start) {
  for (const [i, depth] of walk(text, start)) if (depth < 0) return text.slice(start, i);
  throw new Error(`Unclosed bracket after ${text.slice(start, start + 60)}`);
}

/** Splits at `separator` outside every bracket. */
function split(text, separator) {
  const parts = [];
  let from = 0;
  for (const [i, depth] of walk(text)) if (!depth && text[i] === separator) { parts.push(text.slice(from, i)); from = i + 1; }
  return [...parts, text.slice(from)].map(part => part.trim()).filter(Boolean);
}

const uncommented = text => text.replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '');
const camel = name => name.replace(/_(\w)/g, (_, letter) => letter.toUpperCase());

/** Tauri fills these in itself; everything else comes from the page. */
const INJECTED = /^(?:tauri::)?(?:ipc::)?(?:AppHandle|State|Webview|WebviewWindow|Window|Request)\b/;

/** The plain TypeScript for a plain Rust type; undefined for any other. */
function plain(rust) {
  if (/^(?:&'?\w* ?)?(?:String|str)$/.test(rust)) return 'string';
  if (rust === 'bool') return 'boolean';
  if (/^(?:[iu](?:8|16|32|64|size)|f32|f64)$/.test(rust)) return 'number';
  if (rust === 'Vec<String>') return 'string[]';
}

/** name -> its arguments as the page must send them, for each registered command. */
export function coreCommands(main, sources) {
  const list = inside(main, main.indexOf('generate_handler![') + 'generate_handler!['.length);
  const registered = split(uncommented(list).replace(/#\[[^\]]*\]/g, ''), ',').map(path => path.split('::').at(-1));
  const all = sources.map(uncommented).join('\n');
  return new Map(registered.map(name => {
    const found = new RegExp(`#\\[tauri::command[^\\n]*\\n(?:\\s*#\\[[^\\n]*\\n)*\\s*(?:pub(?:\\([^)]*\\))? )?(?:async )?fn ${name}(?:<[^(]*>)?\\(`).exec(all);
    if (!found) return [name, null];
    const args = new Map(split(inside(all, found.index + found[0].length), ',').map(argument => {
      const colon = argument.indexOf(':');
      return [argument.slice(0, colon).replace(/^mut /, '').trim(), argument.slice(colon + 1).trim()];
    }).filter(([, type]) => !INJECTED.test(type)).map(([arg, type]) => {
      const inner = /^Option<(.+)>$/s.exec(type)?.[1];
      return [camel(arg), { optional: inner !== undefined, type: plain(inner ?? type) }];
    }));
    return [name, args];
  }));
}

/** The body of an exported interface as name -> type. */
function members(types, name) {
  const start = types.indexOf(`export interface ${name} {`);
  if (start < 0) throw new Error(`No interface ${name}.`);
  return new Map(split(uncommented(inside(types, types.indexOf('{', start) + 1)), ';').map(member => {
    const [, key, optional, type] = /^'?([\w-]+)'?(\??):\s*([\s\S]+)$/.exec(member);
    return [key, { optional: optional === '?', type }];
  }));
}

/** name -> its arguments as `Commands` types them. */
export function pageCommands(types) {
  return new Map([...members(types, 'Commands')].map(([name, { type }]) => {
    const [args] = split(inside(type, 1), ',');
    if (args === 'undefined') return [name, new Map()];
    const forms = split(args, '|').map(form => new Map(split(inside(form, 1), ';').map(member => {
      const [, key, mark, value] = /^(\w+)(\??):\s*([\s\S]+)$/.exec(member);
      return [key, { mark, value }];
    })));
    const merged = new Map();
    for (const key of new Set(forms.flatMap(form => [...form.keys()]))) {
      const uses = forms.map(form => form.get(key));
      const parts = uses.filter(Boolean).flatMap(use => split(use.value, '|'));
      merged.set(key, {
        optional: uses.some(use => !use || use.mark === '?' || use.value === 'never') || parts.includes('null'),
        types: [...new Set(parts)].filter(part => part !== 'null' && part !== 'never'),
      });
    }
    return [name, merged];
  }));
}

/** Every event name the core sends to the page. */
export function coreEvents(sources) {
  const names = new Set();
  for (const source of sources) {
    for (const call of uncommented(source).matchAll(/\.emit(_to)?\(/g)) {
      const args = split(inside(call.input, call.index + call[0].length), ',');
      const name = /^"([\w-]+)"$/.exec(args[call[1] ? 1 : 0] ?? '')?.[1];
      if (!name) throw new Error(`An event name that is no plain text: ${args.slice(0, 2).join(', ').slice(0, 80)}`);
      names.add(name);
    }
  }
  return names;
}

/** What the two sides do not agree on, one line each. `page` is the UI's own code without its types. */
export function differences({ main, sources, types, page }) {
  const problems = [];
  const core = coreCommands(main, sources);
  const ui = pageCommands(types);
  for (const [name, args] of core) {
    if (!args) { problems.push(`${name} is registered, but no #[tauri::command] function has that name`); continue; }
    const typed = ui.get(name);
    if (!typed) { if (!CORE_ONLY.has(name)) problems.push(`command ${name} is missing in tauri.ts`); continue; }
    for (const [arg, { optional, type }] of args) {
      const sent = typed.get(arg);
      if (!sent) problems.push(`${name}: tauri.ts lacks the argument ${arg}`);
      else if (sent.optional && !optional) problems.push(`${name}: ${arg} may be left out in tauri.ts, but the core needs it`);
      else if (type && sent.types.some(one => /^(?:string|number|boolean)(?:\[\])?$/.test(one) && one !== type)) {
        problems.push(`${name}: ${arg} is ${type} in the core and ${sent.types.join(' | ')} in tauri.ts`);
      }
    }
    for (const arg of typed.keys()) if (!args.has(arg)) problems.push(`${name}: the core has no argument ${arg}`);
  }
  // Written out in the UI's code, or built from its start (`harness_run_${action}`).
  const starts = [...page.matchAll(/`(\w+_)\$\{/g)].map(match => match[1]);
  const used = name => page.includes(`'${name}'`) || starts.some(start => name.startsWith(start));
  for (const name of ui.keys()) {
    if (!core.has(name)) problems.push(`command ${name} is in tauri.ts, but the core does not register it`);
    if (!used(name)) problems.push(`command ${name} is typed, but the UI never calls it`);
  }
  const events = coreEvents(sources);
  const listened = members(types, 'Events');
  for (const name of events) if (!listened.has(name) && !CORE_ONLY.has(name)) problems.push(`event ${name} is missing in tauri.ts`);
  for (const name of listened.keys()) {
    if (!events.has(name)) problems.push(`event ${name} is in tauri.ts, but the core never sends it`);
    if (!used(name)) problems.push(`event ${name} is typed, but the UI does not listen for it`);
  }
  return problems;
}

const read = (folder, wanted) => readdirSync(folder, { recursive: true, withFileTypes: true })
  .filter(entry => entry.isFile() && wanted(entry.name)).map(entry => readFileSync(join(entry.parentPath, entry.name), 'utf8'));

/** Both sides of this repository. */
export function contract(root) {
  const ui = join(root, 'ui', 'src');
  return {
    main: readFileSync(join(root, 'src-tauri', 'src', 'main.rs'), 'utf8'),
    sources: read(join(root, 'src-tauri', 'src'), name => name.endsWith('.rs')),
    types: readFileSync(join(ui, 'tauri.ts'), 'utf8'),
    page: read(ui, name => /\.tsx?$/.test(name) && !/\.test\.|^mock|^tauri\.ts$/.test(name)).join('\n'),
  };
}

/** Checks that every hollow engine step called from Rust has a matching case in hollow.js. */
export function hollowStepDifferences(rust, hollowJs) {
  const called = new Set([...uncommented(rust).matchAll(/run_step(?:_with_refresh)?\(\s*[^,]+,\s*"([a-z_]+)"/g)].map(m => m[1]));
  const handled = new Set([...uncommented(hollowJs).matchAll(/case\s+['"]([a-z_]+)['"]\s*:/g)].map(m => m[1]));
  const problems = [];
  for (const step of [...called].sort()) {
    if (!handled.has(step)) problems.push(`hollow step "${step}" is called by the core, but hollow.js has no case for it`);
  }
  return problems;
}

/** Checks that every local bridge RPC method invoked by the CLI is handled by local_bridge.rs. */
export function bridgeMethodDifferences(cliSources, bridgeRs) {
  const called = new Set();
  for (const src of cliSources) {
    for (const m of uncommented(src).matchAll(/(?<!\btx)(?:\.(?:call|send)|bridge_call)\(\s*"([a-z_]+)"/g)) called.add(m[1]);
  }
  const server = uncommented(bridgeRs);
  const handled = new Set([
    ...[...server.matchAll(/"([a-z_]+)"\s*=>/g)].map(m => m[1]),
    ...[...server.matchAll(/request\.method\s*[!=]=\s*"([a-z_]+)"/g)].map(m => m[1]),
  ]);
  const problems = [];
  for (const method of [...called].sort()) {
    if (!handled.has(method)) problems.push(`bridge method "${method}" is called by progravity-cli, but local_bridge.rs does not handle it`);
  }
  return problems;
}

/** Hollow-engine and local-bridge contracts for this repository. */
export function extraContracts(root) {
  const src = join(root, 'src-tauri', 'src');
  const cliSources = [
    readFileSync(join(src, 'bin', 'progravity-cli.rs'), 'utf8'),
    ...read(join(src, 'bin', 'progravity-cli'), name => name.endsWith('.rs')),
  ];
  return [
    ...hollowStepDifferences(
      read(src, name => name.endsWith('.rs')).join('\n'),
      readFileSync(join(src, 'hollow.js'), 'utf8'),
    ),
    ...bridgeMethodDifferences(cliSources, readFileSync(join(src, 'local_bridge.rs'), 'utf8')),
  ];
}
