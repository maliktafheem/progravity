// Zero-dependency syntax highlighter for code blocks, diffs, and project files.
// Maps tokens directly to the app's existing 5 high-contrast token classes (.tk-key, .tk-str, .tk-num, .tk-com, .tk-fn).

export type HlClass = 'tk-key' | 'tk-str' | 'tk-num' | 'tk-com' | 'tk-fn';
export interface HlToken { s: string; c?: HlClass }

type Family = 'js' | 'rust' | 'py' | 'go' | 'c' | 'json' | 'sh' | 'ps' | 'css' | 'html' | 'sql' | 'kv';

const LANG_MAP: Record<string, Family> = {
  js: 'js', jsx: 'js', mjs: 'js', cjs: 'js', ts: 'js', tsx: 'js', mts: 'js', cts: 'js', javascript: 'js', typescript: 'js',
  rs: 'rust', rust: 'rust',
  py: 'py', python: 'py', pyw: 'py',
  go: 'go', golang: 'go',
  c: 'c', h: 'c', cpp: 'c', cc: 'c', cxx: 'c', hpp: 'c', hh: 'c', java: 'c', cs: 'c', csharp: 'c', kt: 'c', kotlin: 'c', swift: 'c', zig: 'c', dart: 'c',
  json: 'json', jsonc: 'json', json5: 'json',
  sh: 'sh', bash: 'sh', zsh: 'sh', shell: 'sh', dockerfile: 'sh',
  ps1: 'ps', psm1: 'ps', psd1: 'ps', pwsh: 'ps', powershell: 'ps',
  css: 'css', scss: 'css', sass: 'css', less: 'css',
  html: 'html', htm: 'html', xml: 'html', svg: 'html', vue: 'html', svelte: 'html',
  sql: 'sql', sqlite: 'sql', pgsql: 'sql', postgres: 'sql', mysql: 'sql',
  yml: 'kv', yaml: 'kv', toml: 'kv', ini: 'kv', env: 'kv', conf: 'kv', properties: 'kv',
};

const KEYWORDS: Record<Family, Set<string>> = {
  js: new Set(['as', 'async', 'await', 'break', 'case', 'catch', 'class', 'const', 'continue', 'debugger', 'default', 'delete', 'do', 'else', 'enum', 'export', 'extends', 'false', 'finally', 'for', 'from', 'function', 'get', 'if', 'implements', 'import', 'in', 'instanceof', 'interface', 'keyof', 'let', 'new', 'null', 'of', 'private', 'protected', 'public', 'readonly', 'return', 'satisfies', 'set', 'static', 'super', 'switch', 'this', 'throw', 'true', 'try', 'type', 'typeof', 'undefined', 'var', 'void', 'while', 'with', 'yield']),
  rust: new Set(['as', 'async', 'await', 'break', 'const', 'continue', 'crate', 'dyn', 'else', 'enum', 'extern', 'false', 'fn', 'for', 'if', 'impl', 'in', 'let', 'loop', 'match', 'mod', 'move', 'mut', 'pub', 'ref', 'return', 'self', 'Self', 'static', 'struct', 'super', 'trait', 'true', 'type', 'unsafe', 'use', 'where', 'while']),
  py: new Set(['and', 'as', 'assert', 'async', 'await', 'break', 'case', 'class', 'continue', 'def', 'del', 'elif', 'else', 'except', 'False', 'finally', 'for', 'from', 'global', 'if', 'import', 'in', 'is', 'lambda', 'match', 'None', 'nonlocal', 'not', 'or', 'pass', 'raise', 'return', 'True', 'try', 'while', 'with', 'yield']),
  go: new Set(['break', 'case', 'chan', 'const', 'continue', 'default', 'defer', 'else', 'fallthrough', 'false', 'for', 'func', 'go', 'goto', 'if', 'import', 'interface', 'iota', 'map', 'nil', 'package', 'range', 'return', 'select', 'struct', 'switch', 'true', 'type', 'var']),
  c: new Set(['abstract', 'auto', 'bool', 'break', 'case', 'catch', 'char', 'class', 'const', 'constexpr', 'continue', 'default', 'delete', 'do', 'double', 'else', 'enum', 'explicit', 'export', 'extern', 'false', 'final', 'float', 'for', 'friend', 'func', 'goto', 'if', 'implements', 'import', 'inline', 'int', 'interface', 'let', 'long', 'namespace', 'new', 'nil', 'noexcept', 'null', 'nullptr', 'override', 'package', 'private', 'protected', 'public', 'return', 'short', 'signed', 'sizeof', 'static', 'struct', 'super', 'switch', 'template', 'this', 'throw', 'throws', 'true', 'try', 'typedef', 'typename', 'union', 'unsigned', 'using', 'val', 'var', 'virtual', 'void', 'volatile', 'while']),
  json: new Set(['true', 'false', 'null']),
  sh: new Set(['case', 'do', 'done', 'elif', 'else', 'esac', 'export', 'fi', 'for', 'function', 'if', 'in', 'local', 'readonly', 'return', 'select', 'then', 'until', 'while', 'true', 'false']),
  ps: new Set(['begin', 'break', 'catch', 'class', 'continue', 'data', 'do', 'else', 'elseif', 'end', 'enum', 'exit', 'filter', 'finally', 'for', 'foreach', 'from', 'function', 'if', 'in', 'param', 'process', 'return', 'switch', 'throw', 'trap', 'try', 'until', 'using', 'while']),
  css: new Set(['important', 'from', 'to', 'and', 'not', 'only', 'or', 'inherit', 'initial', 'unset', 'none', 'auto']),
  html: new Set([]),
  sql: new Set(['select', 'from', 'where', 'join', 'inner', 'left', 'right', 'outer', 'full', 'on', 'as', 'and', 'or', 'not', 'in', 'is', 'null', 'like', 'between', 'order', 'by', 'group', 'having', 'limit', 'offset', 'insert', 'into', 'values', 'update', 'set', 'delete', 'create', 'table', 'index', 'view', 'drop', 'alter', 'add', 'column', 'primary', 'key', 'foreign', 'references', 'unique', 'default', 'distinct', 'union', 'all', 'case', 'when', 'then', 'else', 'end', 'asc', 'desc', 'with', 'returning', 'true', 'false']),
  kv: new Set(['true', 'false', 'null', 'yes', 'no', 'on', 'off']),
};

export function normalizeLang(lang?: string | null): Family | null {
  if (!lang) return null;
  const key = lang.trim().toLowerCase().replace(/^language-/, '').split(/[\s{,]/)[0];
  return LANG_MAP[key] ?? null;
}

export function langFromPath(path?: string | null): Family | null {
  if (!path) return null;
  const name = path.replace(/\\/g, '/').split('/').pop()?.toLowerCase() ?? '';
  if (name === 'dockerfile') return 'sh';
  if (name === 'cargo.toml' || name === 'pyproject.toml') return 'kv';
  const dot = name.lastIndexOf('.');
  if (dot < 0) return null;
  return LANG_MAP[name.slice(dot + 1)] ?? null;
}

function push(out: HlToken[], s: string, c?: HlClass) {
  if (!s) return;
  const last = out[out.length - 1];
  if (last && last.c === c) last.s += s;
  else out.push(c ? { s, c } : { s });
}

function scanQuoted(code: string, start: number, quote: string, multiline: boolean): number {
  let i = start + 1;
  while (i < code.length) {
    const ch = code[i];
    if (ch === '\\' && quote !== '`') { i += 2; continue; }
    if (ch === '\\' && quote === '`') { i += 2; continue; }
    if (!multiline && (ch === '\n' || ch === '\r')) return i;
    if (ch === quote) return i + 1;
    i += 1;
  }
  return code.length;
}

function tokenizeHtml(code: string): HlToken[] {
  const out: HlToken[] = [];
  let i = 0;
  while (i < code.length) {
    if (code.startsWith('<!--', i)) {
      const end = code.indexOf('-->', i + 4);
      const next = end < 0 ? code.length : end + 3;
      push(out, code.slice(i, next), 'tk-com');
      i = next;
      continue;
    }
    if (code[i] === '<' && /[!/A-Za-z?]/.test(code[i + 1] ?? '')) {
      const close = code.indexOf('>', i + 1);
      const end = close < 0 ? code.length : close + 1;
      const tag = code.slice(i, end);
      let j = 0;
      const m = /^<\/?[A-Za-z?!][\w:-]*/.exec(tag);
      if (m) { push(out, m[0], 'tk-key'); j = m[0].length; }
      while (j < tag.length) {
        const ch = tag[j];
        if (ch === '"' || ch === "'") {
          const q = scanQuoted(tag, j, ch, true);
          push(out, tag.slice(j, q), 'tk-str');
          j = q;
        } else if (/[A-Za-z_:@-]/.test(ch)) {
          let k = j + 1;
          while (k < tag.length && /[\w:-]/.test(tag[k])) k++;
          push(out, tag.slice(j, k), 'tk-fn');
          j = k;
        } else if (tag.startsWith('/>', j) || ch === '>') {
          const len = tag.startsWith('/>', j) ? 2 : 1;
          push(out, tag.slice(j, j + len), 'tk-key');
          j += len;
        } else {
          push(out, ch);
          j += 1;
        }
      }
      i = end;
      continue;
    }
    const nextLt = code.indexOf('<', i + 1);
    const end = nextLt < 0 ? code.length : nextLt;
    push(out, code.slice(i, end));
    i = end;
  }
  return out;
}

function tokenizeGeneral(code: string, fam: Family): HlToken[] {
  if (fam === 'html') return tokenizeHtml(code);
  const out: HlToken[] = [];
  const kws = KEYWORDS[fam];
  const hashComment = fam === 'py' || fam === 'sh' || fam === 'ps' || fam === 'kv';
  const slashComment = fam === 'js' || fam === 'rust' || fam === 'go' || fam === 'c' || fam === 'json' || fam === 'css';
  const dashComment = fam === 'sql';
  const blockComment = slashComment || fam === 'sql';
  const caseFold = fam === 'sql' || fam === 'ps';
  let i = 0;

  while (i < code.length) {
    const ch = code[i];
    const next = code[i + 1];

    // Comments
    if ((slashComment && ch === '/' && next === '/') || (dashComment && ch === '-' && next === '-') || (hashComment && ch === '#')) {
      const nl = code.indexOf('\n', i);
      const end = nl < 0 ? code.length : nl;
      push(out, code.slice(i, end), 'tk-com');
      i = end;
      continue;
    }
    if (blockComment && ch === '/' && next === '*') {
      const end = code.indexOf('*/', i + 2);
      const to = end < 0 ? code.length : end + 2;
      push(out, code.slice(i, to), 'tk-com');
      i = to;
      continue;
    }
    if (fam === 'ps' && ch === '<' && next === '#') {
      const end = code.indexOf('#>', i + 2);
      const to = end < 0 ? code.length : end + 2;
      push(out, code.slice(i, to), 'tk-com');
      i = to;
      continue;
    }

    // Triple-quoted strings in Python
    if (fam === 'py' && (code.startsWith('"""', i) || code.startsWith("'''", i))) {
      const delim = code.slice(i, i + 3);
      const end = code.indexOf(delim, i + 3);
      const to = end < 0 ? code.length : end + 3;
      push(out, code.slice(i, to), 'tk-str');
      i = to;
      continue;
    }

    // Strings (skip Rust lifetimes like 'a / 'static)
    if (ch === '"' || ch === '`' || (ch === "'" && !(fam === 'rust' && /[A-Za-z_]/.test(next ?? '') && code[i + 2] !== "'"))) {
      const end = scanQuoted(code, i, ch, ch === '`');
      // In JSON, object keys ("foo":) highlight as tk-fn for fast scannability
      if (fam === 'json' && ch === '"') {
        let look = end;
        while (look < code.length && (code[look] === ' ' || code[look] === '\t')) look++;
        push(out, code.slice(i, end), code[look] === ':' ? 'tk-fn' : 'tk-str');
      } else {
        push(out, code.slice(i, end), 'tk-str');
      }
      i = end;
      continue;
    }

    // CSS hex colors & @rules
    if (fam === 'css' && ch === '@' && /[A-Za-z-]/.test(next ?? '')) {
      let j = i + 1;
      while (j < code.length && /[\w-]/.test(code[j])) j++;
      push(out, code.slice(i, j), 'tk-key');
      i = j;
      continue;
    }
    if (fam === 'css' && ch === '#' && /[0-9A-Fa-f]{3}/.test(code.slice(i + 1, i + 4))) {
      let j = i + 1;
      while (j < code.length && /[0-9A-Fa-f]/.test(code[j])) j++;
      push(out, code.slice(i, j), 'tk-num');
      i = j;
      continue;
    }

    // Rust / C# / Python attributes or decorators
    if ((fam === 'py' && ch === '@' && /[A-Za-z_]/.test(next ?? '')) || (fam === 'c' && ch === '#' && (i === 0 || code[i - 1] === '\n'))) {
      let j = i + 1;
      while (j < code.length && /[\w.]/.test(code[j])) j++;
      push(out, code.slice(i, j), 'tk-key');
      i = j;
      continue;
    }

    // PowerShell / shell variables ($foo, ${foo})
    if ((fam === 'ps' || fam === 'sh') && ch === '$' && /[A-Za-z_{?]/.test(next ?? '')) {
      let j = i + 1;
      if (code[j] === '{') {
        const end = code.indexOf('}', j + 1);
        j = end < 0 ? code.length : end + 1;
      } else {
        while (j < code.length && /[\w:]/.test(code[j])) j++;
      }
      push(out, code.slice(i, j), 'tk-fn');
      i = j;
      continue;
    }

    // Numbers
    if (/[0-9]/.test(ch) && (i === 0 || !/[A-Za-z_$]/.test(code[i - 1]))) {
      let j = i + 1;
      while (j < code.length && /[0-9a-fA-FxXoObB._eE+-]/.test(code[j])) {
        if ((code[j] === '+' || code[j] === '-') && code[j - 1] !== 'e' && code[j - 1] !== 'E') break;
        j++;
      }
      if (fam === 'css') while (j < code.length && /[a-zA-Z%]/.test(code[j])) j++;
      push(out, code.slice(i, j), 'tk-num');
      i = j;
      continue;
    }

    // Identifiers, keywords, functions, types, YAML/TOML/CSS keys
    if (/[A-Za-z_$]/.test(ch) || (fam === 'css' && ch === '-' && next === '-')) {
      let j = i + 1;
      const ident = fam === 'css' || fam === 'kv' || fam === 'ps' ? /[\w-]/ : /[\w$]/;
      while (j < code.length && ident.test(code[j])) j++;
      const word = code.slice(i, j);
      const cmp = caseFold ? word.toLowerCase() : word;

      if (fam === 'kv') {
        let look = j;
        while (look < code.length && (code[look] === ' ' || code[look] === '\t')) look++;
        if (code[look] === ':' || code[look] === '=') { push(out, word, 'tk-fn'); i = j; continue; }
      }
      if (fam === 'css') {
        let look = j;
        while (look < code.length && (code[look] === ' ' || code[look] === '\t')) look++;
        if (code[look] === ':') { push(out, word, 'tk-fn'); i = j; continue; }
      }

      if (kws.has(cmp)) {
        push(out, word, 'tk-key');
      } else if (fam === 'rust' && code[j] === '!') {
        push(out, word + '!', 'tk-fn');
        j += 1;
      } else {
        let look = j;
        while (look < code.length && code[look] === ' ') look++;
        if (code[look] === '(') push(out, word, 'tk-fn');
        else if (/^[A-Z][A-Za-z0-9_]*$/.test(word) && word.length > 1 && /[a-z]/.test(word)) push(out, word, 'tk-fn');
        else push(out, word);
      }
      i = j;
      continue;
    }

    push(out, ch);
    i += 1;
  }
  return out;
}

const BLOCK_CACHE = new Map<string, HlToken[]>();
const LINE_CACHE = new Map<string, HlToken[]>();
const MAX_BLOCK_CACHE = 256;
const MAX_LINE_CACHE = 1024;
const MAX_BLOCK_CHARS = 80_000;
const MAX_LINE_CHARS = 2_000;

function cachePut(cache: Map<string, HlToken[]>, limit: number, key: string, value: HlToken[]) {
  if (cache.size >= limit) {
    const first = cache.keys().next().value;
    if (first !== undefined) cache.delete(first);
  }
  cache.set(key, value);
}

/** Syntax-highlights a multi-line code block. Returns null when the language is unknown or the block is huge.
 *  Pass `cache = false` for live streaming blocks so partial prefixes do not evict completed blocks. */
export function highlightCode(code: string, lang?: string | null, cache = true): HlToken[] | null {
  if (!code || code.length > MAX_BLOCK_CHARS) return null;
  const fam = normalizeLang(lang);
  if (!fam) return null;
  const key = `${fam}\0${code}`;
  const hit = BLOCK_CACHE.get(key);
  if (hit) return hit;
  const tokens = tokenizeGeneral(code, fam);
  if (cache) cachePut(BLOCK_CACHE, MAX_BLOCK_CACHE, key, tokens);
  return tokens;
}

/** Syntax-highlights a single line of a file or diff (using its path extension). */
export function highlightLine(line: string, path?: string | null): HlToken[] | null {
  if (!line || line.length > MAX_LINE_CHARS) return null;
  const fam = langFromPath(path);
  if (!fam) return null;
  const key = `${fam}\0${line}`;
  const hit = LINE_CACHE.get(key);
  if (hit) return hit;
  const tokens = tokenizeGeneral(line, fam);
  cachePut(LINE_CACHE, MAX_LINE_CACHE, key, tokens);
  return tokens;
}
