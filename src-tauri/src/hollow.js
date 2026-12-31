// Hollow-origin same-origin transport bridge running inside the zero-Angular
// `https://gemini.google.com/app` host (real `/app` HTML/CSS/fonts +
// 66 KB `www.google.com/js/bg/*.js` BotGuard VM only; all 79 Angular/Wiz JS bundles stripped).
//
// Security invariant: Google cookies, WIZ tokens (d2zJAe, SNlM0e,
// qKIAYe, Ylro7b, PI9WOb, FdrFJe), SAPISIDHASH headers, and WebChannel session IDs
// (gsessionid, SID) NEVER leave this page. Rust passes only non-secret parameters
// (stream ID, model/mode/think IDs, prompt/toolMentions/conversationId) and receives
// only booleans, status metadata, and reply frames.
(() => {
const runStep = async (step, a) => {
  const ORIGIN = 'https://gemini.google.com';
  const ENDPOINT = 'https://geminiweb-pa.clients6.google.com/v1/processSession';
  const BATCH_ENDPOINT = 'https://gemini.google.com/_/BardChatUi/data/batchexecute';
  const USAGE_GRAPHQL_ENDPOINT = 'https://gemini.google.com/_/BardChatUi/graphql/schemas/GEMINI_WEB_GRAPHQL/executeQuery';
  const USAGE_QUERY_SIGNATURE = '2/5lDNmBrHIZkSoin7wYb4bP/STTnKMgWgTsrorauoKeg=';
  const USAGE_VARIABLES = JSON.stringify({
    includeUsageLimits: true,
    g1Request: {
      entrypoints: [
        'GEMINI_USAGE_SETTINGS_UPGRADE_BANNER',
        'GEMINI_USAGE_SETTINGS_AI_CREDITS_UPSELL_CARD',
        'GEMINI_USAGE_SETTINGS_UPGRADE_AND_CREDITS_BANNER',
      ],
    },
    workspaceRequest: {
      recommendationsForSurfaceRequests: [
        {
          recommendationSurface: { rpOnramp: 'GEMINI_CHAT_USAGE_LIMITS_UPSELL', version: '1' },
          maxRecommendationCount: 1,
        },
      ],
    },
  });
  const UPLOAD_ENDPOINT = 'https://push.clients6.google.com/upload/';
  const UPLOAD_TENANT_ID = 'bard-storage';
  // Rust sends a file in parts of exactly this many bytes but the last (`hollow.rs` `UPLOAD_PART_BYTES`).
  const UPLOAD_PART_BYTES = 4 * 1024 * 1024;
  const UPLOAD_MAX_PARTS = 1024; // 4 GiB, above the 2 GB video limit
  const UPLOAD_MAX_PENDING = 4;
  const UPLOAD_IDLE_MS = 2 * 60 * 1000;
  const ALLOWED_MEDIA_STARTS = [
    'https://lh3.googleusercontent.com/gg-dl/',
    'https://lh3.googleusercontent.com/gg/',
  ];
  const ALLOWED_MEDIA_HOP_HOSTS = [
    'https://lh3.googleusercontent.com/',
    'https://lh3.google.com/',
    'https://work.fife.usercontent.google.com/',
  ];
  const withAlrYes = rawUrl => {
    const u = new URL(rawUrl);
    u.searchParams.set('alr', 'yes');
    return u.toString();
  };
  const state = (window.__pgHollow ||= { tokens: {}, streams: new Map(), reqId: 100000 });
  const { tokens, streams } = state;
  // The newest starts by stream ID: whether Rust closed one (Stop, a timeout), so its prompt must no
  // longer go out, and whether its prompt was posted.
  const starts = (state.starts ||= new Map());
  const noteStart = (id, start) => {
    starts.delete(id);
    starts.set(id, start);
    if (starts.size > 64) starts.delete(starts.keys().next().value);
    return start;
  };
  // An open stream is read ten times a second. One left unread this long from ping to ping has no
  // reader any more (measured between pings, so a sleeping computer does not count).
  const STREAM_LEFT_MS = 3 * 60 * 1000;
  const dropStream = id => {
    const entry = streams.get(id);
    if (!entry) return;
    entry.closed = true;
    try { entry.controller.abort(); } catch {}
    if (entry.wake) { const w = entry.wake; entry.wake = null; w(); }
    streams.delete(id);
  };
  const wakeEntry = entry => {
    if (entry && entry.wake) {
      const w = entry.wake;
      entry.wake = null;
      w();
    }
  };
  // The host reads this narrow result; install drain + long-poll drainWait once per document.
  if (!state.drain) Object.defineProperty(state, 'drain', { value: id => {
    const entry = streams.get(String(id));
    if (!entry) return { missing: true };
    entry.unread = 0;
    const data = entry.chunks.join('');
    entry.chunks.length = 0;
    const out = { data, done: entry.done, error: entry.error, status: entry.status,
      polls: entry.polls, pollErrors: entry.pollErrors, reconnecting: !!entry.reconnecting };
    if (entry.done) streams.delete(String(id));
    return out;
  } });
  if (!state.drainWait) Object.defineProperty(state, 'drainWait', { value: async (id, waitMs = 250) => {
    const key = String(id);
    const entry = streams.get(key);
    if (!entry) return { missing: true };
    if (entry.chunks.length > 0 || entry.done || entry.error || !waitMs) {
      return state.drain(key);
    }
    await new Promise(resolve => {
      let timer;
      const done = () => {
        if (typeof clearTimeout === 'function') clearTimeout(timer);
        if (entry.wake === done) entry.wake = null;
        resolve();
      };
      entry.wake = done;
      timer = setTimeout(done, waitMs);
    });
    return state.drain(key);
  } });

  const sleep = ms => new Promise(r => setTimeout(r, ms));
  // A request that got no answer at all (offline, a dropped connection) rejects with a TypeError, which
  // elsewhere means a bug. Its own class lets Rust tell the person so; aborts and the rest pass through.
  class NetworkError extends Error { constructor() { super('network'); this.name = 'NetworkError'; } }
  // One that hangs counts the same. Requests with a signal of their own are ended by whoever holds it.
  const REQUEST_MS = 60000;
  const DOWNLOAD_MS = 110000; // just under the core's own limit for a step
  const fetch = (url, opts) => globalThis.fetch(url, { signal: AbortSignal.timeout(REQUEST_MS), ...opts })
    .catch(e => { throw e instanceof TypeError || (e && e.name === 'TimeoutError') ? new NetworkError() : e; });
  // Errors leave this page only as one of these short codes (security review 2026-12-13, "Free-text
  // errors from the page"): an exception's text can quote what it failed on (a `JSON.parse` error
  // quotes the page's text, a fetch error its URL), which could one day hold a token.
  const OWN_ERROR_CODES = new Set([
    'bg_vm_init_timeout', 'bg_warmup_timeout', 'bg_init_timeout', 'bg_snapshot_timeout',
    'unexpected_bg_script_origin', 'bg_script_load_failed', 'blocked_non_bg_script_url',
  ]);
  const errCode = (err, network = false) => {
    if (err && typeof err.message === 'string' && OWN_ERROR_CODES.has(err.message)) return err.message;
    const name = err && typeof err.name === 'string' ? err.name : '';
    if (name === 'AbortError') return 'aborted';
    if (name === 'TimeoutError') return 'timeout';
    if (name === 'SyntaxError') return 'bad_json';
    if (name === 'NetworkError') return 'fetch_failed';
    // `fetch` rejects with a TypeError when the network fails; elsewhere a TypeError is a bug.
    if (name === 'TypeError' && network) return 'fetch_failed';
    return 'unexpected';
  };
  const zx = () => Math.random().toString(36).slice(2, 14).padEnd(12, 'a');
  const hexNonce = () => {
    const b = new Uint8Array(16);
    crypto.getRandomValues(b);
    return Array.from(b, x => x.toString(16).padStart(2, '0')).join('');
  };

  const b64ToBytes = b64 => {
    const bin = atob(String(b64 || ''));
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  };

  const bytesToB64 = bytes => {
    let bin = '';
    const chunk = 0x8000;
    for (let i = 0; i < bytes.length; i += chunk) {
      bin += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
    }
    return btoa(bin);
  };

  const getCookie = name => {
    const prefix = name + '=';
    for (const part of document.cookie.split(';')) {
      const trimmed = part.trim();
      if (trimmed.startsWith(prefix)) return trimmed.slice(prefix.length);
    }
    return null;
  };

  const sapisidPart = async (scheme, cookieVal, ts) => {
    const data = new TextEncoder().encode(`${ts} ${cookieVal} ${ORIGIN}`);
    const digest = await crypto.subtle.digest('SHA-1', data);
    const hex = Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, '0')).join('');
    return `${scheme} ${ts}_${hex}`;
  };

  const buildAuthorizationHeader = async () => {
    const ts = Math.floor(Date.now() / 1000);
    const parts = [];
    const sapisid = getCookie('SAPISID') || getCookie('__Secure-3PAPISID') || '';
    const p1 = getCookie('__Secure-1PAPISID') || '';
    const p3 = getCookie('__Secure-3PAPISID') || '';
    if (sapisid) parts.push(await sapisidPart('SAPISIDHASH', sapisid, ts));
    if (p1) parts.push(await sapisidPart('SAPISID1PHASH', p1, ts));
    if (p3) parts.push(await sapisidPart('SAPISID3PHASH', p3, ts));
    return parts.join(' ');
  };

  const sha256Hex = async text => {
    const data = new TextEncoder().encode(String(text));
    const digest = await crypto.subtle.digest('SHA-256', data);
    return Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, '0')).join('');
  };

  // BotGuard: run ONLY the 66 KB `www.google.com/js/bg/*.js` VM inside the zero-Angular
  // `/app` document (with real CSS, fonts, SSR DOM, and WIZ_global_data) using Gemini's
  // exact `Waa/Create` + `JRb` initialization parameters. If a full page's `default_BardChatUi`
  // manager is already present (e.g. unit tests), reuse it without spawning a second VM.
  const WAA_CREATE_URL = 'https://waa-pa.clients6.google.com/$rpc/google.internal.waa.v1.Waa/Create';
  const WAA_API_KEY = 'AIzaSyBGb5fGAyC-pRcRU6MUHb__b_vKha71HRE';
  const WAA_REQUEST_KEY = 'br1aemAN9owlYRs9NnsA';

  const findPageBotguardManager = () => {
    const N = window.default_BardChatUi;
    if (!N || typeof N !== 'object') return null;
    if (state.bgMgrKey && typeof N[state.bgMgrKey] === 'function') {
      try {
        const mgr = N[state.bgMgrKey]();
        if (mgr && typeof mgr.snapshot === 'function') return mgr;
      } catch {}
    }
    for (const k of Object.keys(N)) {
      const fn = N[k];
      if (typeof fn !== 'function' || fn.length > 1) continue;
      let src = '';
      try { src = Function.prototype.toString.call(fn); } catch { continue; }
      if (src.includes('isDisposed()') && src.includes('new ')) {
        try {
          const mgr = fn();
          if (mgr && typeof mgr.snapshot === 'function' && typeof mgr.pause === 'function') {
            state.bgMgrKey = k;
            return mgr;
          }
        } catch {}
      }
    }
    return null;
  };

  const loadScriptOnce = url => new Promise((resolve, reject) => {
    const full = url.startsWith('//') ? `https:${url}` : url;
    if (!full.startsWith('https://www.google.com/js/bg/')) {
      return reject(new Error('unexpected_bg_script_origin'));
    }
    state.loadedBgScripts ||= new Set();
    if (state.loadedBgScripts.has(full)) return resolve();
    const s = document.createElement('script');
    const existingNonce = document.querySelector('script[nonce]')?.nonce;
    if (existingNonce) s.nonce = existingNonce;
    let srcVal = full;
    if (window.trustedTypes && typeof window.trustedTypes.createPolicy === 'function') {
      state.bgTtPolicy ||= window.trustedTypes.createPolicy('progravity-bg', {
        createScriptURL: u => {
          if (typeof u !== 'string' || !u.startsWith('https://www.google.com/js/bg/')) {
            throw new Error('blocked_non_bg_script_url');
          }
          return u;
        },
      });
      srcVal = state.bgTtPolicy.createScriptURL(full);
    }
    s.src = srcVal;
    // One start waits for this script on behalf of every chat.
    const limit = setTimeout(() => s.onerror(), 20000);
    s.onload = () => {
      clearTimeout(limit);
      state.loadedBgScripts.add(full);
      try { s.remove(); } catch {}
      resolve();
    };
    s.onerror = () => {
      clearTimeout(limit);
      try { s.remove(); } catch {}
      reject(new Error('bg_script_load_failed'));
    };
    (document.head || document.documentElement).appendChild(s);
  });

  const BG_TTL_MS = 45 * 60 * 1000;

  const initStandaloneBotguard = async (forceRefresh = false) => {
    const bg = (state.bg ||= { ready: false, initPromise: null, asyncSnapshot: null, dispose: null, createdAt: 0, lastStage: 'uninitialized' });
    const expired = bg.createdAt > 0 && (Date.now() - bg.createdAt) > BG_TTL_MS;
    if (!forceRefresh && !expired && bg.ready && typeof bg.asyncSnapshot === 'function') {
      return { ok: true, stage: 'ok' };
    }
    if (bg.initPromise) return bg.initPromise;
    bg.initPromise = (async () => {
      try {
        if (typeof bg.dispose === 'function') {
          try { bg.dispose(); } catch {}
          bg.dispose = null;
        }
        bg.ready = false;
        bg.asyncSnapshot = null;
        const res = await fetch(WAA_CREATE_URL, {
          signal: AbortSignal.timeout(20000),
          method: 'POST',
          credentials: 'omit',
          headers: {
            'Content-Type': 'application/json+protobuf',
            'X-Goog-Api-Key': WAA_API_KEY,
            'X-User-Agent': 'grpc-web-javascript/0.1',
          },
          body: JSON.stringify([WAA_REQUEST_KEY]),
        });
        if (!res.ok) {
          bg.lastStage = `waa_create_http_${res.status}`;
          return { ok: false, stage: bg.lastStage };
        }
        const data = await res.json();
        let challenge = null;
        if (Array.isArray(data) && typeof data[1] === 'string' && data[1].length > 0) {
          const bin = atob(data[1]);
          const shifted = new Uint8Array(bin.length);
          for (let i = 0; i < bin.length; i++) shifted[i] = (bin.charCodeAt(i) + 97) & 0xff;
          challenge = JSON.parse(new TextDecoder().decode(shifted));
        } else if (Array.isArray(data) && Array.isArray(data[0])) {
          challenge = data[0];
        }
        if (!Array.isArray(challenge)) {
          bg.lastStage = 'waa_challenge_missing';
          return { ok: false, stage: bg.lastStage };
        }
        const off = challenge[0] === 'bfkj' ? 1 : 0;
        const scriptUrlField = challenge[off + 1];
        const scriptUrl = Array.isArray(scriptUrlField)
          ? scriptUrlField.find(x => typeof x === 'string' && x.includes('/js/bg/'))
          : (typeof scriptUrlField === 'string' ? scriptUrlField : null);
        const bytecode = challenge[off + 3];
        const progName = challenge[off + 4];
        const oaRaw = challenge[off + 6];
        if (!scriptUrl || typeof bytecode !== 'string' || typeof progName !== 'string') {
          bg.lastStage = 'waa_challenge_malformed';
          return { ok: false, stage: bg.lastStage };
        }
        await loadScriptOnce(scriptUrl);
        const entry = window[progName];
        if (!entry || typeof entry.a !== 'function') {
          bg.lastStage = 'bg_global_missing';
          return { ok: false, stage: bg.lastStage };
        }
        // Mirror Gemini's JRb flags (HQb/IQb from challenge field 7).
        const cFlags = [];
        const xFlags = [];
        let oa5;
        if (typeof oaRaw === 'string' && oaRaw.length > 0) {
          try {
            const oa = JSON.parse(oaRaw);
            if (Array.isArray(oa)) {
              oa5 = oa[4];
              if (Array.isArray(oa[5])) {
                for (const item of oa[5]) {
                  if (!Array.isArray(item)) continue;
                  if (Number(item[1]) <= 53) { cFlags.push(Number(item[0])); xFlags.push(1); }
                  else { cFlags.push(Number(item[0])); xFlags.push(2); }
                }
              }
            }
          } catch {}
        }
        const noop = () => {};
        const vm = await Promise.race([
          new Promise(resolve => {
            entry.a(bytecode, (fn, disposeFn) => resolve({ fn, disposeFn }), true, undefined, noop, [cFlags, xFlags], oa5, false, [noop, noop, noop, noop], undefined);
          }),
          sleep(15000).then(() => { throw new Error('bg_vm_init_timeout'); }),
        ]);
        const snapFn = vm && vm.fn;
        if (typeof snapFn !== 'function') {
          bg.lastStage = 'bg_snapfn_missing';
          return { ok: false, stage: bg.lastStage };
        }
        bg.asyncSnapshot = snapFn;
        bg.dispose = typeof vm.disposeFn === 'function' ? vm.disposeFn : null;
        // Warm up with one initial snapshot to confirm the VM is live before priming.
        const tok = await Promise.race([
          new Promise(resolve => snapFn(resolve, [undefined, undefined, undefined, undefined])),
          sleep(10000).then(() => { throw new Error('bg_warmup_timeout'); }),
        ]);
        bg.ready = typeof tok === 'string' && tok.startsWith('!');
        bg.createdAt = bg.ready ? Date.now() : 0;
        bg.lastStage = bg.ready ? 'ok' : 'invalid_token';
        return { ok: bg.ready, stage: bg.lastStage };
      } catch (err) {
        bg.ready = false;
        bg.lastStage = errCode(err);
        return { ok: false, stage: bg.lastStage };
      } finally {
        bg.initPromise = null;
      }
    })();
    return bg.initPromise;
  };

  const ensureBotguard = async () => {
    const bg = (state.bg ||= { ready: false, initPromise: null, asyncSnapshot: null, lastStage: 'uninitialized' });
    const mgr = findPageBotguardManager();
    if (mgr) {
      try {
        const tok = await Promise.race([
          mgr.snapshot({}),
          sleep(15000).then(() => { throw new Error('bg_init_timeout'); }),
        ]);
        bg.ready = typeof tok === 'string' && tok.startsWith('!');
        bg.lastStage = bg.ready ? 'ok' : 'invalid_token';
      } catch (err) {
        bg.ready = false;
        bg.lastStage = errCode(err);
      }
      return { ok: bg.ready, stage: bg.lastStage };
    }
    return initStandaloneBotguard();
  };

  const getBotguardToken = async (queryText, salt, conversationId, parentResponseId = '') => {
    const qh = await sha256Hex(`${queryText || ''}${salt}`);
    const nod = {
      qh,
      cid: conversationId || '',
      prqid: '',
      prsid: parentResponseId || '',
    };
    const mgr = findPageBotguardManager();
    if (mgr) {
      try {
        const token = await Promise.race([
          mgr.snapshot({ Nod: nod }),
          sleep(15000).then(() => { throw new Error('bg_snapshot_timeout'); }),
        ]);
        const ok = typeof token === 'string' && token.startsWith('!');
        return { ok, token: ok ? token : '', stage: ok ? 'ok' : 'invalid_token' };
      } catch (err) {
        return { ok: false, token: '', stage: errCode(err) };
      }
    }
    const snapStandalone = async () => {
      const token = await Promise.race([
        new Promise(resolve => state.bg.asyncSnapshot(resolve, [nod, undefined, undefined, undefined])),
        sleep(15000).then(() => { throw new Error('bg_snapshot_timeout'); }),
      ]);
      const ok = typeof token === 'string' && token.startsWith('!');
      return { ok, token: ok ? token : '', stage: ok ? 'ok' : 'invalid_token' };
    };
    let init = await initStandaloneBotguard();
    if (!init.ok || !state.bg || typeof state.bg.asyncSnapshot !== 'function') {
      return { ok: false, token: '', stage: init.stage || 'bg_not_ready' };
    }
    try {
      const first = await snapStandalone();
      if (first.ok) return first;
      // Invalid token from an existing VM: invalidate and refresh once so BotGuard never stays wedged for 45 min.
      state.bg.ready = false;
      state.bg.createdAt = 0;
    } catch {
      state.bg.ready = false;
      state.bg.createdAt = 0;
    }
    init = await initStandaloneBotguard(true);
    if (!init.ok || !state.bg || typeof state.bg.asyncSnapshot !== 'function') {
      return { ok: false, token: '', stage: init.stage || 'bg_not_ready' };
    }
    try {
      const retry = await snapStandalone();
      if (!retry.ok) { state.bg.ready = false; state.bg.createdAt = 0; }
      return retry;
    } catch (err) {
      state.bg.ready = false;
      state.bg.createdAt = 0;
      return { ok: false, token: '', stage: errCode(err) };
    }
  };

  const pushVarint = (arr, v) => {
    let n = v >>> 0;
    while (n >= 0x80) { arr.push((n & 0x7f) | 0x80); n >>>= 7; }
    arr.push(n);
  };

  const pushBytesField = (arr, fieldNum, raw) => {
    pushVarint(arr, (fieldNum << 3) | 2);
    pushVarint(arr, raw.length);
    for (const b of raw) arr.push(b);
  };

  const encodeModelHeaderBin = (hexId = '', mode = 0, think = 0, locale = 'en-GB') => {
    const bytes = [0x08, 0x01];
    if (hexId) {
      pushBytesField(bytes, 5, new TextEncoder().encode(hexId));
    }
    if (locale) {
      pushBytesField(bytes, 7, new TextEncoder().encode(locale));
    }
    pushVarint(bytes, 8 << 3);
    pushVarint(bytes, 0);
    const feats = [];
    for (const f of [4, 33, 22, 5, 6, 8, 16, 19, 20, 38]) pushVarint(feats, f);
    pushBytesField(bytes, 9, feats);
    pushVarint(bytes, 12 << 3);
    pushVarint(bytes, 2);
    if (mode > 0) { bytes.push(0x78); pushVarint(bytes, mode); }
    if (think > 0) { pushVarint(bytes, 16 << 3); pushVarint(bytes, think); }
    state.clientUuid ||= crypto.randomUUID().toUpperCase();
    pushBytesField(bytes, 17, new TextEncoder().encode(state.clientUuid));
    if (tokens.cfb2h) {
      const f18 = [];
      pushBytesField(f18, 1, new TextEncoder().encode(tokens.cfb2h));
      pushBytesField(bytes, 18, f18);
    }
    try {
      const tz = Intl.DateTimeFormat().resolvedOptions().timeZone;
      if (tz) pushBytesField(bytes, 28, new TextEncoder().encode(tz));
    } catch {}
    let bin = '';
    for (const b of bytes) bin += String.fromCharCode(b);
    return btoa(bin);
  };

  const extractWizKey = (html, key) => {
    const needle = '"' + key + '":"';
    const start = html.indexOf(needle);
    if (start < 0) return null;
    let i = start + needle.length, out = '';
    while (i < html.length && out.length < 4096) {
      const ch = html[i++];
      if (ch === '"') {
        try { return JSON.parse('"' + out + '"'); } catch { return null; }
      }
      if (ch === '\\' && i < html.length) out += ch + html[i++];
      else out += ch;
    }
    return null;
  };

  const encodeSessionHeaderBin = turnUuid => {
    const id = turnUuid || crypto.randomUUID().toUpperCase();
    const bytes = [];
    pushBytesField(bytes, 1, new TextEncoder().encode(id));
    pushVarint(bytes, 2 << 3);
    pushVarint(bytes, 1);
    let bin = '';
    for (const b of bytes) bin += String.fromCharCode(b);
    return btoa(bin);
  };

  const buildHandshakeHeaders = async (modelHexId, mode, think, authUser, locale, turnUuid) => {
    const lines = [
      `X-Goog-Api-Key:${tokens.d2zJAe || ''}`,
      `x-goog-ext-525001261-bin:${encodeModelHeaderBin(modelHexId, mode, think, locale)}`,
      'x-goog-ext-73010989-bin:CAA=',
      `x-goog-ext-525005358-bin:${encodeSessionHeaderBin(turnUuid)}`,
      'x-goog-ext-73010990-bin:CAAQABgA',
      'X-WebChannel-Content-Type:application/json+protobuf',
    ];
    const auth = await buildAuthorizationHeader();
    if (auth) {
      lines.push(`Authorization:${auth}`);
      lines.push(`X-Goog-AuthUser:${Number.isInteger(authUser) ? authUser : 0}`);
    }
    if (tokens.PI9WOb) {
      lines.push(`X-Server-Token:${tokens.PI9WOb}`);
    }
    return lines.join('\r\n') + '\r\n';
  };

  // `signal` takes back a prompt that closing the stream overtakes. Other uplinks go out either way.
  const postUplink = async (entry, ofs, payload, signal) => {
    const rid = entry.rid++;
    const sess = `gsessionid=${encodeURIComponent(entry.gsid)}&SID=${encodeURIComponent(entry.sid)}`;
    const url = `${ENDPOINT}?VER=8&${sess}&RID=${rid}&AID=${entry.aid}&zx=${zx()}&t=1`;
    const body = `count=1&ofs=${ofs}&req0___data__=${encodeURIComponent(JSON.stringify(payload))}`;
    const res = await fetch(url, {
      method: 'POST',
      credentials: 'include',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
      body,
      signal,
    });
    return { status: res.status };
  };

  const postUplinkBatch = async (entry, ofs, payloads, signal) => {
    const rid = entry.rid++;
    const sess = `gsessionid=${encodeURIComponent(entry.gsid)}&SID=${encodeURIComponent(entry.sid)}`;
    const url = `${ENDPOINT}?VER=8&${sess}&RID=${rid}&AID=${entry.aid}&zx=${zx()}&t=1`;
    const parts = [`count=${payloads.length}`, `ofs=${ofs}`];
    for (let i = 0; i < payloads.length; i++) {
      parts.push(`req${i}___data__=${encodeURIComponent(JSON.stringify(payloads[i]))}`);
    }
    const res = await fetch(url, {
      method: 'POST',
      credentials: 'include',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
      body: parts.join('&'),
      signal,
    });
    return { status: res.status };
  };

  // Scan incoming WebChannel chunks to keep entry.aid current for ~60s long-poll
  // reconnects and detect ack/terminal frames without exposing session IDs.
  // The core refuses a frame over 2 MiB (`protocol.rs` MAX_WC_FRAME), so the page never holds
  // more than that for one: a bigger length, or a length line that never ends, ends the stream.
  const MAX_FRAME = 2 * 1024 * 1024;
  const observeChunk = (entry, chunk) => {
    // Only advance entry.aid on complete length-prefixed WebChannel frames (<len>\n<body>),
    // so a mid-frame network drop never resumes past a half-received frame.
    entry.frameBuf = (entry.frameBuf || '') + chunk;
    while (entry.frameBuf.length > 0) {
      const trimmedStart = entry.frameBuf.replace(/^\s+/, '');
      if (trimmedStart.length !== entry.frameBuf.length) entry.frameBuf = trimmedStart;
      const nl = entry.frameBuf.indexOf('\n');
      if (nl === -1) {
        if (entry.frameBuf.length > 32) { entry.error = 'frame_too_large'; entry.frameBuf = ''; }
        break;
      }
      const lenStr = entry.frameBuf.slice(0, nl).trim();
      const len = Number(lenStr);
      if (Number.isInteger(len) && len > MAX_FRAME) { entry.error = 'frame_too_large'; entry.frameBuf = ''; break; }
      if (!Number.isInteger(len) || len <= 0) {
        // Fallback: discard malformed header line.
        entry.frameBuf = entry.frameBuf.slice(nl + 1);
        continue;
      }
      if (entry.frameBuf.length < nl + 1 + len) break;
      const frame = entry.frameBuf.slice(nl + 1, nl + 1 + len);
      entry.frameBuf = entry.frameBuf.slice(nl + 1 + len);
      // Parse BEFORE queuing for Rust so WebChannel handshake ["c", "<SID>", ...] frames never cross IPC
      // and pure keepalive ["noop"] frames don't churn IPC. Never forward unparsed/malformed frames across IPC.
      let batch;
      try { batch = JSON.parse(frame); } catch {
        entry.error = 'bad_frame';
        entry.frameBuf = '';
        wakeEntry(entry);
        break;
      }
      if (!Array.isArray(batch)) {
        entry.error = 'bad_frame';
        entry.frameBuf = '';
        wakeEntry(entry);
        break;
      }
      const forwarded = [];
      let filtered = false;
      for (const pair of batch) {
        if (!Array.isArray(pair) || pair.length < 2) {
          forwarded.push(pair);
          continue;
        }
        const [id, payload] = pair;
        if (Number.isSafeInteger(id) && id > entry.aid) entry.aid = id;
        if (!Array.isArray(payload)) {
          forwarded.push(pair);
          continue;
        }
        const msg = payload[0];
        // Never forward WebChannel handshake ["c", "<SID>", ...] across IPC.
        if (msg === 'c') {
          filtered = true;
          continue;
        }
        forwarded.push(pair);
        if (msg === 'close') entry.terminal = true;
        if (!Array.isArray(msg)) continue;
        if (msg.length === 1 && Array.isArray(msg[0]) && !msg[0].length) entry.acked = true;
        if (msg.length === 4 && msg[0] === null && msg[1] === null && msg[2] === null &&
            Array.isArray(msg[3]) && !msg[3].length) entry.terminal = true;
      }
      if (!filtered) {
        entry.chunks.push(`${len}\n${frame}`);
        wakeEntry(entry);
      } else if (forwarded.length > 0) {
        const clean = JSON.stringify(forwarded);
        entry.chunks.push(`${clean.length}\n${clean}`);
        wakeEntry(entry);
      }
    }
  };

  // Statuses that say "later", not "no".
  const busy = status => status === 408 || status === 429 || status >= 500;

  const openStreamInternal = async opts => {
    if (!tokens.d2zJAe) return { ok: false, stage: 'bootstrap_required', status: 0 };
    const id = String(opts.id);
    dropStream(id);
    let rid = 10000 + Math.floor(Math.random() * 70000);
    const turnUuid = opts.turnUuid || crypto.randomUUID().toUpperCase();
    const headers = await buildHandshakeHeaders(
      opts.modelHexId || '',
      opts.mode || 0,
      opts.think || 0,
      opts.authUser || 0,
      opts.locale || 'en-GB',
      turnUuid
    );
    const handshake = () => fetch(`${ENDPOINT}?VER=8&RID=${rid++}&CVER=22&X-HTTP-Session-Id=gsessionid&$httpHeaders=${encodeURIComponent(headers)}&zx=${zx()}&t=1`, {
      signal: AbortSignal.timeout(20000),
      method: 'POST',
      credentials: 'include',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
      body: 'count=0',
    });
    // Nothing of the message is out yet, so a dropped connection or a busy server gets one more try.
    let hsRes = await handshake().catch(e => { if (errCode(e, true) !== 'fetch_failed') throw e; return null; });
    if (!hsRes || busy(hsRes.status)) {
      await sleep(1500);
      hsRes = await handshake();
    }
    const gsid = hsRes.headers.get('X-HTTP-Session-Id') || '';
    const hsBody = await hsRes.text();
    if (hsRes.status !== 200 || !gsid) {
      return { ok: false, stage: 'handshake', status: hsRes.status };
    }
    const sidMatch = hsBody.match(/\["c","([^"]+)"/);
    if (!sidMatch) {
      return { ok: false, stage: 'sid', status: hsRes.status };
    }
    const sid = sidMatch[1];
    const controller = new AbortController();
    const entry = {
      controller,
      gsid,
      sid,
      rid,
      aid: 0,
      chunks: [],
      polls: 0,
      pollErrors: 0,
      acked: false,
      terminal: false,
      closed: false,
      done: false,
      error: null,
      status: 0,
    };
    streams.set(id, entry);

    // Start downlink long-poll reader in-page; reconnect on ~60s idle closes until terminal.
    const sess = `gsessionid=${encodeURIComponent(gsid)}&SID=${encodeURIComponent(sid)}`;
    (async () => {
      let refusals = 0; // in a row, by Google
      let lost = 0; // in a row, connections
      let emptyPolls = 0;
      try {
        // The core ends a reply that stays silent, so a long one is read for as long as it takes.
        while (!entry.closed && !entry.terminal && !entry.error && !controller.signal.aborted) {
          entry.polls++;
          emptyPolls++;
          try {
            const dlUrl = `${ENDPOINT}?${sess}&VER=8&RID=rpc&AID=${entry.aid}&CI=0&TYPE=xmlhttp&zx=${zx()}&t=1`;
            const res = await fetch(dlUrl, {
              method: 'GET',
              credentials: 'include',
              signal: controller.signal,
            });
            entry.status = res.status;
            if (!res.ok || !res.body) {
              const code = `http_${Number(res.status) || 0}`;
              if (busy(res.status)) throw Object.assign(new Error('busy'), { retry: code });
              entry.error = code;
              break;
            }
            // A new poll replays from the last complete frame, including after a clean EOF.
            entry.frameBuf = '';
            const reader = res.body.getReader();
            const dec = new TextDecoder();
            const READ_TIMEOUT = Symbol('read_timeout');
            while (true) {
              let readTimer;
              const got = await Promise.race([
                reader.read(),
                new Promise(resolve => { readTimer = setTimeout(() => resolve(READ_TIMEOUT), 75000); }),
              ]);
              if (typeof clearTimeout === 'function') clearTimeout(readTimer);
              if (got === READ_TIMEOUT) {
                await reader.cancel().catch(() => {});
                throw Object.assign(new Error('read_timeout'), { retry: 'read_timeout' });
              }
              const { value, done } = got;
              if (done) break;
              if (value && value.byteLength) {
                refusals = lost = 0;
                emptyPolls = 0;
                entry.reconnecting = false;
                const txt = dec.decode(value, { stream: true });
                observeChunk(entry, txt);
                if (entry.error) { await reader.cancel().catch(() => {}); break; }
              }
            }
            const tail = dec.decode();
            if (tail) {
              refusals = lost = 0;
              observeChunk(entry, tail);
            }
            if (entry.closed || entry.terminal || entry.error || controller.signal.aborted) break;
            // Polls that end at once with nothing in them must not hammer Google.
            await sleep(100 * 2 ** Math.min(6, Math.max(0, emptyPolls - 1)));
          } catch (err) {
            if (controller.signal.aborted || entry.closed || entry.terminal) break;
            entry.pollErrors++;
            // Only retry the reader. Resume the same session at the last complete
            // frame, never resend the prompt or an approval. For a lost network
            // the core owns the idle deadline and closes this reader on Stop.
            // HTTP refusals and busy responses keep their separate limits.
            const code = err.retry || errCode(err, true);
            const managed = opts.managedReader === true && code === 'fetch_failed';
            // Counted apart: a long outage must not use up the patience for a busy server after it.
            const tries = code === 'fetch_failed' ? ++lost : ++refusals;
            if ((code !== 'fetch_failed' && !err.retry) || (!managed && tries >= 8)) {
              entry.error = code;
              break;
            }
            entry.reconnecting = true;
            await sleep(1000 * Math.min(managed ? 12 : 8, 2 ** (tries - 1)));
          }
        }
      } finally {
        entry.done = true;
        wakeEntry(entry);
      }
    })();
    return { ok: true, id, entry };
  };

  const buildOfs0Payload = (opts, queryText, bgToken, salt, turnUuid) => {
    const modelHexId = opts.modelHexId || '';
    const locale = opts.locale || 'en-GB';
    const uuid = turnUuid || crypto.randomUUID().toUpperCase();
    const inner = new Array(99).fill(null);
    let attSlot = null;
    if (Array.isArray(opts.attachments) && opts.attachments.length > 0) {
      attSlot = opts.attachments
        .filter(att => att && typeof att.fileRef === 'string' && att.fileRef.startsWith('/contrib_service/'))
        .map(att => [
          // Field 2 is Gemini's file kind (1 image, 3 text, 16 code, 11 PDF...; Rust's file_kind).
          [att.fileRef, Number.isInteger(att.kind) ? att.kind : 1, null, att.mime || 'application/octet-stream', att.uuid || crypto.randomUUID()],
          att.filename || 'file',
          null, null, null, null, null, null,
          [0],
        ]);
      if (attSlot.length === 0) attSlot = null;
    }
    inner[0] = [queryText, 0, null, attSlot, null, null, 0];
    if (opts.mediaTool === 1 || opts.mediaTool === 2) {
      // Gemini web's Video tool (FarisHijazi/gemini-web-api, video.py, captured from the web UI): the
      // message's field 10 carries the media tool flag, 1 landscape or 2 portrait, with the aspect code
      // in field 56 (16 landscape, 17 portrait) and an empty field 55. Gemini takes it only as a
      // follow-up turn in an existing conversation.
      inner[0].push(null, null, [null, null, null, null, null, null, [[null, null, null, opts.mediaTool]]]);
      inner[54] = [];
      inner[55] = [[opts.mediaTool === 2 ? 17 : 16]];
    }
    // Gemini web's Create music tool (Lyria), as its page sent it on 2026-12-19: the message's field 10
    // holds tool 3 in its field 7.11, field 50 is 21, and the header and field 23 name feature 5.
    // Unlike Video it works as a chat's first turn. The page's newer feature list goes with it.
    if (opts.mediaTool === 3) {
      inner[0].push(null, null, [null, null, null, null, null, null, [null, null, null, null, null, null, null, null, null, null, 3]]);
    }
    inner[1] = [locale];
    inner[3] = bgToken || ''; // Field 4 (.1.8.5.1.4): BotGuard attestation token (qh = SHA-256(queryText + salt))
    inner[4] = salt;          // Field 5 (.1.8.5.1.5): 16-byte hex salt
    inner[6] = [1];
    inner[7] = 1;
    if (Array.isArray(opts.toolMentions) && opts.toolMentions.length > 0) {
      // Field 10 (0-based index 9): repeated assistant.lamda.ToolMention ([connectorId, displayName])
      inner[9] = opts.toolMentions;
    }
    inner[11] = 0; // .1.8.5.1.12
    inner[17] = [[Number.isInteger(opts.turnIndex) && opts.turnIndex > 0 ? opts.turnIndex : 0]];
    inner[18] = 0; // .1.8.5.1.19
    if (opts.temporary) {
      // Field 46 (0-based index 45): temporary chat flag (stays out of Gemini history).
      inner[45] = 1;
    }
    // .1.8.5.1.50: 21 for music, 1 for Deep Research.
    inner[49] = opts.mediaTool === 3 ? 21 : opts.mediaTool === 4 || opts.mediaTool === 5 ? 1 : 0;
    inner[53] = 0; // .1.8.5.1.54
    inner[59] = uuid;
    inner[61] = []; // .1.8.5.1.62 (GeminiInChromeMetadata)
    if (opts.conversationId) {
      // Field 72 (0-based index 71): conversation continuation / follow-up / consent-card reference
      const cont = [opts.conversationId];
      if (opts.continuationToken) {
        cont[7] = opts.continuationToken;
      }
      inner[71] = cont;
    }
    // Real-page session flags (0-based index = protobuf field - 1), observed verbatim in
    // signed-in tool-turn captures (2026-12-06/07):
    inner[10] = 1;                    // .1.8.5.1.11 int 1
    inner[27] = 1;                    // .1.8.5.1.28 int 1
    inner[30] = [4, 27, 28, 16, 19, 12]; // .1.8.5.1.31 client tool/feature capabilities
    inner[41] = [2];                  // .1.8.5.1.42.1 int 2
    inner[68] = 2;   // .1.8.5.1.69 int 2
    inner[79] = 1;   // .1.8.5.1.80 int 1
    inner[80] = 1;   // .1.8.5.1.81 int 1
    inner[91] = 1;   // .1.8.5.1.92 int 1
    inner[96] = 0;   // .1.8.5.1.97 int 0
    inner[98] = 1;   // .1.8.5.1.99 int 1
    // Gemini web's Deep research tool, as its page sent it on 2026-12-19: 4 asks for the research plan
    // (Gemini answers with a plan and a Start research button), 5 is the button's turn, which starts
    // the research on Google's side. Both name feature 1 and set fields 55 and 56; the start also
    // sets field 98.
    if (opts.mediaTool === 4 || opts.mediaTool === 5) {
      inner[54] = [[[[1]]]];
      inner[55] = [[1]];
      if (opts.mediaTool === 5) inner[97] = [0, 1];
    }
    const feature = opts.mediaTool === 3 ? 5 : opts.mediaTool === 4 || opts.mediaTool === 5 ? 1 : 0;
    if (feature) {
      inner[22] = [null, null, null, null, null, null, null, [1, null, [feature], null, 1]];
      inner[30] = [4, 52, 27, 28, 48, 54, 16, 19, 12, 41];
    }
    const head = [1, modelHexId, locale, uuid];
    if (feature) head[4] = [1, null, [feature], null, 1];
    return [[
      head,
      0,
      null,
      null,
      null,
      null,
      null,
      [null, null, null, null, [inner, null, null, 1]],
    ]];
  };

  // Read-only: the newest turns of conversation `cid` as Gemini web reads a chat (hNvQHb). Returns
  // { turns } or { error } with the reply's shape in types and sizes only, for the log.
  const readTurns = async cid => {
    const qs = new URLSearchParams({ rpcids: 'hNvQHb', 'source-path': `/app/${cid.slice(2)}`, hl: 'en-GB',
      _reqid: String((state.reqId += 100000)), rt: 'c' });
    if (tokens.cfb2h) qs.set('bl', tokens.cfb2h);
    if (tokens.FdrFJe) qs.set('f.sid', tokens.FdrFJe);
    const freq = JSON.stringify([[['hNvQHb', JSON.stringify([cid, 4, null, 1, [1], [4], null, 1]), null, 'generic']]]);
    const res = await fetch(`${BATCH_ENDPOINT}?${qs.toString()}`, {
      method: 'POST', credentials: 'include',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded;charset=UTF-8' },
      body: `f.req=${encodeURIComponent(freq)}&at=${encodeURIComponent(tokens.SNlM0e)}&`,
    });
    if (!res.ok) return { error: { ok: false, stage: 'read_failed', status: res.status } };
    const txt = await res.text();
    let turns = null;
    const kind = v => Array.isArray(v) ? `a${v.length}` : v === null ? 'n' : typeof v === 'string' ? `s${v.length}` : typeof v;
    let seen = 'no_row';
    for (const line of txt.split('\n')) {
      if (!line.startsWith('[')) continue;
      let rows; try { rows = JSON.parse(line); } catch { continue; }
      for (const row of rows) {
        if (Array.isArray(row) && row[0] === 'wrb.fr' && row[1] === 'hNvQHb') {
          seen = row.map(kind).join(',');
          if (typeof row[2] !== 'string') continue;
          try { const body = JSON.parse(row[2]); seen += ` body=${Array.isArray(body) ? body.map(kind).join(',') : kind(body)}`; turns = body[0]; } catch {}
        }
      }
    }
    if (!Array.isArray(turns)) return { error: { ok: false, stage: 'no_turns', status: res.status, shape: seen } };
    return { turns };
  };

  // One batchexecute call strictly in-page: Gemini's parsed reply to `rpc`, or null. Callers return
  // only what they checked in it, never the reply itself.
  const callRpc = async (rpc, payload) => {
    const qs = new URLSearchParams({ rpcids: rpc, 'source-path': '/app', hl: 'en-GB',
      _reqid: String((state.reqId += 100000)), rt: 'c' });
    if (tokens.cfb2h) qs.set('bl', tokens.cfb2h);
    if (tokens.FdrFJe) qs.set('f.sid', tokens.FdrFJe);
    const freq = JSON.stringify([[[rpc, JSON.stringify(payload), null, 'generic']]]);
    const res = await fetch(`${BATCH_ENDPOINT}?${qs.toString()}`, {
      method: 'POST', credentials: 'include',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded;charset=UTF-8' },
      body: `f.req=${encodeURIComponent(freq)}&at=${encodeURIComponent(tokens.SNlM0e)}&`,
    });
    if (!res.ok) return { status: res.status, body: null };
    // Gemini's error, numbers only: `[5, null, [[<type>, [1201, …]]]]` is "Couldn't find
    // conversation." (code 5, reason 1201).
    let body = null, error = null, reason = null;
    for (const line of (await res.text()).split('\n')) {
      if (!line.startsWith('[')) continue;
      let rows; try { rows = JSON.parse(line); } catch { continue; }
      for (const row of rows) {
        if (!Array.isArray(row) || row[0] !== 'wrb.fr' || row[1] !== rpc) continue;
        if (typeof row[2] === 'string') { try { body = JSON.parse(row[2]); } catch {} }
        if (Array.isArray(row[5]) && typeof row[5][0] === 'number') {
          error = row[5][0];
          const r = row[5][2] && row[5][2][0] && row[5][2][0][1] && row[5][2][0][1][0];
          if (typeof r === 'number') reason = r;
        }
      }
    }
    return { status: res.status, body, error, reason };
  };
  const NOTEBOOK_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
  const notebookId = v => typeof v === 'string' && NOTEBOOK_ID.test(v.replace(/^notebooks\//, '')) ? v.replace(/^notebooks\//, '') : null;
  // CNgdBe omits the repeated notebook field for an empty account. Accept only
  // the observed empty envelope with its metadata rows, never a failed RPC.
  const notebookList = ({ body, status, error }) => {
    if (status !== 200 || error != null || !Array.isArray(body)) return null;
    if (Array.isArray(body[2])) return body[2];
    if (body.length === 4 && body[0] === null && body[1] === null && body[2] === null &&
        Array.isArray(body[3]) && body[3].length && body[3].every(row => Array.isArray(row) &&
          typeof row[0] === 'number' && typeof row[1] === 'string' && typeof row[2] === 'string')) return [];
    return null;
  };
  // A notebook's chats from MaZiqc. Gemini answers a bare [] for an empty notebook (live 2026-12-21);
  // any shape but that and [_, _, [chats]] is null, never read as empty: deleting cascades to the chats.
  const notebookChats = body => Array.isArray(body) && body.length === 0 ? [] : Array.isArray(body?.[2]) ? body[2] : null;

  const sweepVideoDownloads = () => {
    const downloads = state.videoDownloads;
    if (!downloads || downloads.size === 0) return;
    const now = Date.now();
    for (const [k, d] of downloads) {
      if (now - d.createdAt > 5 * 60 * 1000) downloads.delete(k);
    }
  };

  switch (step) {
    case 'ping':
      for (const [id, entry] of [...streams]) {
        entry.unread ||= Date.now();
        if (Date.now() - entry.unread > STREAM_LEFT_MS) dropStream(id);
      }
      sweepVideoDownloads();
      return {
        ok: true,
        origin: location.origin,
        pathname: location.pathname,
        // The browser's own error page in place of Gemini's: there is no connection.
        offline: location.protocol === 'chrome-error:',
        streams: streams.size,
        // A signed-out page has the API key but no SNlM0e, which every signed-in RPC needs.
        bootstrapped: !!(tokens.d2zJAe && tokens.d2zJAe.startsWith('AIza') && tokens.SNlM0e),
      };

    case 'bootstrap': {
      // Read WIZ_global_data directly from the already-loaded stripped /app document when present,
      // falling back to fetch('/app') only if needed (e.g., offline tests or pre-hydration).
      // Store tokens strictly in-page; return ONLY booleans and buildLabel to Rust.
      let status = 200;
      let redirectedToSignIn = false;
      let htmlLen = 0;
      // The document's own data is stale when it loaded signed out (no SNlM0e) and the user has
      // signed in since: fetch a fresh /app then (fresh-user test 2026-12-13).
      // `fresh` (Google refused the tokens in use) always fetches: the document still holds those.
      const fresh = !!(a && a.fresh);
      const wiz = fresh || state.refetched ? null : window.WIZ_global_data;
      if (wiz && typeof wiz === 'object' && typeof wiz.d2zJAe === 'string' && wiz.d2zJAe.startsWith('AIza')
          && typeof wiz.SNlM0e === 'string' && wiz.SNlM0e) {
        for (const k of ['d2zJAe', 'SNlM0e', 'qKIAYe', 'Ylro7b', 'PI9WOb', 'cfb2h', 'FdrFJe']) {
          const v = wiz[k];
          if (typeof v === 'string' && v.length > 0) tokens[k] = v; else delete tokens[k];
        }
      } else {
        const res = await fetch('/app', { credentials: 'include', redirect: 'follow' });
        status = res.status;
        const finalUrl = res.url || '';
        redirectedToSignIn = finalUrl.includes('accounts.google.com') || finalUrl.includes('/sorry');
        const html = await res.text();
        htmlLen = html.length;
        // A server error page has no tokens and says nothing about the ones in use.
        if (!fresh || status < 500) {
          state.refetched ||= fresh;
          for (const k of ['d2zJAe', 'SNlM0e', 'qKIAYe', 'Ylro7b', 'PI9WOb', 'cfb2h', 'FdrFJe']) {
            const v = extractWizKey(html, k);
            if (v) tokens[k] = v; else delete tokens[k];
          }
        }
      }
      const hasSapisid = !!(getCookie('SAPISID') || getCookie('__Secure-3PAPISID'));
      let bgInit = { ok: false, stage: 'skipped' };
      // Without SNlM0e no signed-in request can go out, so the robot check would be wasted: the
      // first-use wait bootstraps every few seconds, and repeated failed Waa/Create calls are
      // the kind of pattern Google flags (PR #13 review).
      if (!redirectedToSignIn && hasSapisid && tokens.d2zJAe && tokens.SNlM0e) {
        bgInit = await ensureBotguard();
      }
      return {
        status,
        redirectedToSignIn,
        htmlLen,
        hasSapisid,
        hasApiKey: !!(tokens.d2zJAe && tokens.d2zJAe.startsWith('AIza')),
        hasSnlm0e: !!tokens.SNlM0e,
        // Signed in, not sent to sign-in, and still no SNlM0e: Gemini's one-time welcome, terms
        // or age page stands in front of the app for an account that never used Gemini.
        // An error page (5xx) also lacks SNlM0e but is not a welcome page.
        setupNeeded: hasSapisid && !redirectedToSignIn && status === 200 && !tokens.SNlM0e,
        hasPushId: !!tokens.qKIAYe,
        hasPctx: !!tokens.Ylro7b,
        hasServerToken: !!tokens.PI9WOb,
        bgReady: !!bgInit.ok,
        bgStage: bgInit.stage || (state.bg && state.bg.lastStage) || 'unknown',
        buildLabel: tokens.cfb2h && tokens.cfb2h.startsWith('boq_') ? tokens.cfb2h : null,
      };
    }

    case 'warm_tools': {
      // Gemini's own page opens a request with an empty query while its user still types, and commits the
      // prompt in a second message. An uncommitted one asks Gemini nothing.
      const opts = Object.assign({}, a, { id: String(a.id), attachments: [] });
      const salt = hexNonce();
      const turnUuid = crypto.randomUUID().toUpperCase();
      const bgRes = await getBotguardToken('', salt, '', turnUuid);
      if (!bgRes.ok) return { ok: false, stage: `botguard_unavailable:${bgRes.stage}`, status: 0 };
      const opened = await openStreamInternal(opts);
      if (!opened.ok) return opened;
      const { entry } = opened;
      try {
        const res = await postUplink(entry, 0, buildOfs0Payload(opts, '', bgRes.token, salt, turnUuid), entry.controller.signal);
        // The core closes it once our server has seen the readings.
        const until = Date.now() + Number(a.holdMs || 0);
        while (res.status === 200 && !entry.done && !entry.closed && Date.now() < until) await sleep(50);
        return { ok: res.status === 200, status: res.status };
      } finally {
        dropStream(opened.id);
      }
    }

    case 'start_turn': {
      const opts = a || {};
      if (!tokens.PI9WOb) {
        return { ok: false, stage: 'server_token_missing', status: 0, ofs1Attempted: false };
      }
      const prompt = String(opts.prompt || '');
      const id = String(opts.id);
      const cancelled = { ok: false, stage: 'cancelled', status: 0, ofs1Attempted: false };
      if (starts.get(id)?.closed) return cancelled;
      const start = noteStart(id, { closed: false, posted: false });
      const salt = hexNonce();
      const turnUuid = crypto.randomUUID().toUpperCase();
      // Overlap BotGuard snapshot with the WebChannel handshake POST when tokens are present.
      // Catch handshake errors inside Promise.all so BotGuard failures return their allowlisted stage
      // cleanly without surfacing an unhandled rejection first.
      const [bgRes, opened] = tokens.d2zJAe
        ? await Promise.all([
            getBotguardToken(prompt, salt, opts.conversationId || '', opts.parentResponseId || ''),
            openStreamInternal(Object.assign({}, opts, { turnUuid })).catch(err => ({ ok: false, __thrown: err })),
          ])
        : [await getBotguardToken(prompt, salt, opts.conversationId || '', opts.parentResponseId || ''), null];
      if (!bgRes.ok) {
        if (opened && opened.ok) dropStream(opened.id);
        return {
          ok: false,
          stage: `botguard_unavailable:${bgRes.stage}`,
          status: 0,
          ofs1Attempted: false,
          bgOk: false,
          bgStage: bgRes.stage,
        };
      }
      if (start.closed) {
        if (opened && opened.ok) dropStream(opened.id);
        return cancelled;
      }
      if (opened && opened.__thrown) throw opened.__thrown;
      const streamOpened = opened || await openStreamInternal(Object.assign({}, opts, { turnUuid }));
      if (!streamOpened.ok) return streamOpened;
      const entry = streamOpened.entry;
      let started = false;
      const { signal } = entry.controller;
      try {
        if (start.closed) return cancelled;
        const ofs0 = buildOfs0Payload(opts, prompt, bgRes.token, salt, turnUuid);
        const ofs1 = [null, [1, null, null, null, null, null, null, null, [prompt]]];
        if (!opts.batchOfs01) {
          const r0 = await postUplink(entry, 0, ofs0, signal);
          if (r0.status !== 200) {
            return { ok: false, stage: 'ofs0', status: r0.status, ofs1Attempted: false };
          }
          const deadline = Date.now() + 1500;
          while (!entry.acked && !entry.done && Date.now() < deadline) {
            await sleep(25);
          }
          if (start.closed) return cancelled;
        }
        start.posted = true;
        try {
          const res = opts.batchOfs01
            ? await postUplinkBatch(entry, 0, [ofs0, ofs1], signal)
            : await postUplink(entry, 1, ofs1, signal);
          started = res.status === 200;
          return {
            ok: started,
            id: streamOpened.id,
            status: res.status,
            ofs0Status: opts.batchOfs01 ? res.status : 200,
            ofs1Status: res.status,
            ofs1Attempted: true,
            bgOk: bgRes.ok,
            bgStage: bgRes.stage,
          };
        } catch (err) {
          return {
            ok: false,
            stage: opts.batchOfs01 ? 'ofs01_batch_network' : 'ofs1_network',
            status: 0,
            error: errCode(err, true),
            ofs1Attempted: true,
          };
        }
      } finally {
        // Rust drains only successful starts. A rejected uplink must release its own reader.
        if (!started) {
          entry.closed = true;
          entry.controller.abort();
          if (streams.get(streamOpened.id) === entry) streams.delete(streamOpened.id);
        }
      }
    }

    case 'finish_turn': {
      const entry = streams.get(String(a.id));
      if (!entry) return { ok: false, missing: true };
      const res = await postUplink(entry, 2, [null, null, null, [1]]);
      return { ok: res.status === 200, status: res.status };
    }

    case 'drain_stream': return state.drain(a.id);

    case 'close_stream': {
      // Also closes a start still on its way to Google, seen or not: its prompt must not follow.
      const id = String(a.id);
      // `posted` is null for a start this document never saw.
      const start = starts.get(id) || { posted: null };
      start.closed = true;
      noteStart(id, start);
      const posted = start.posted !== null ? start.posted : streams.has(id);
      dropStream(id);
      return { ok: true, posted };
    }

    case 'abort_reply': {
      // Gemini's own Stop button (AbortGeneration): one reply of one conversation, by their ids. Closing the
      // stream only stops our reading, and Google goes on with the reply and its tool calls.
      const ids = [String(a.conversation || ''), String(a.reply || '')];
      if (!/^c_[0-9a-f]{8,64}$/.test(ids[0]) || !/^r_[0-9a-f]{8,64}$/.test(ids[1])) return { ok: false, stage: 'bad_id', status: 0 };
      // Google says yes without it too, and then goes on (live 2026-12-27).
      const routing = String(a.routing || '');
      if (!/^[\w+/=.-]{8,512}$/.test(routing)) return { ok: false, stage: 'bad_routing', status: 0 };
      if (!tokens.SNlM0e) return { ok: false, stage: 'bootstrap_required', status: 0 };
      const r = await callRpc('NkpXw', [ids, [routing]]);
      return { ok: r.status === 200 && r.error == null, status: r.status, error: r.error ?? null };
    }

    case 'batchexecute': {
      // Execute an allowlisted same-origin batchexecute RPC strictly in-page (at/f.sid never leave JS).
      // Only RPCs audited not to echo session/WIZ tokens are allowed to return raw bodies to Rust.
      const ALLOWED_BATCH_RPCS = new Set(['otAQ7b', 'cYRIkd']);
      if (!tokens.SNlM0e) return { ok: false, stage: 'bootstrap_required', status: 0 };
      const rpcId = String((a && a.rpcId) || '');
      if (!rpcId) return { ok: false, stage: 'missing_rpc_id', status: 0 };
      if (!ALLOWED_BATCH_RPCS.has(rpcId)) return { ok: false, stage: 'rpc_not_allowed', status: 0 };
      const payloadStr = typeof a.payload === 'string' ? a.payload : JSON.stringify(a.payload ?? []);
      const reqId = (state.reqId += 100000);
      const qs = new URLSearchParams({
        rpcids: rpcId,
        'source-path': (a && a.sourcePath) || '/app',
        hl: (a && a.locale) || 'en-GB',
        _reqid: String(reqId),
        rt: 'c',
      });
      if (tokens.cfb2h) qs.set('bl', tokens.cfb2h);
      if (tokens.FdrFJe) qs.set('f.sid', tokens.FdrFJe);
      const freq = JSON.stringify([[[rpcId, payloadStr, null, 'generic']]]);
      const body = `f.req=${encodeURIComponent(freq)}&at=${encodeURIComponent(tokens.SNlM0e)}&`;
      const res = await fetch(`${BATCH_ENDPOINT}?${qs.toString()}`, {
        method: 'POST',
        credentials: 'include',
        headers: { 'Content-Type': 'application/x-www-form-urlencoded;charset=UTF-8' },
        body,
      });
      // A refusal's page can carry a fresh token or anything else Google writes: only its status goes back.
      if (!res.ok) return { ok: false, status: res.status };
      return { ok: true, status: res.status, body: await res.text() };
    }

    case 'upload_part': {
      // Resumable upload to push.clients6.google.com/upload/, one part per step, strictly in-page
      // so Push-ID, X-Client-Pctx, the upload URL and Google cookies never leave the hollow page.
      // Part 0 opens the upload; every part goes to Google as it arrives (`upload` at its
      // offset, the last one `upload, finalize`), so the page never holds more than one part of
      // at most 4 MiB, however large the file (live 2026-12-14: holding a 269 MB video and
      // sending it as one request took 2.8 GB). Only the file reference comes back.
      const id = String((a && a.uploadId) || '');
      const index = Number(a && a.index);
      const total = Number(a && a.total);
      const size = Number(a && a.size);
      if (!/^[A-Za-z0-9_-]{8,64}$/.test(id) || !Number.isInteger(index) || !Number.isInteger(total)
          || total < 1 || total > UPLOAD_MAX_PARTS || index < 0 || index >= total
          || !Number.isInteger(size) || size <= (total - 1) * UPLOAD_PART_BYTES || size > total * UPLOAD_PART_BYTES) {
        return { ok: false, stage: 'bad_part' };
      }
      const uploads = (state.uploads ||= new Map());
      // Uploads nobody finished (the app quit or Rust gave up) are dropped after a while, and only
      // a few are kept at once, oldest dropped first.
      const now = Date.now();
      for (const [key, up] of uploads) {
        // Not the one asked for: a part may run as long as this before it is sent again.
        if (key !== id && now - up.touched > UPLOAD_IDLE_MS) uploads.delete(key);
      }
      let up = uploads.get(id);
      if (a && a.resume && up && up.next === -1) {
        // The start itself ran out of time: begin again.
        up.controller.abort();
        uploads.delete(id);
        up = undefined;
      }
      // `resume`: the last try of this part got no clear answer, so go on from where Google has it.
      const resume = !!(a && a.resume) && !!up && up.next === index;
      if (index === 0 ? up && !resume : (!up || up.total !== total || up.size !== size || up.next !== index)) {
        uploads.delete(id);
        return { ok: false, stage: index === 0 ? 'bad_part' : 'part_out_of_order' };
      }
      const last = index === total - 1;
      const bytes = b64ToBytes(a && a.base64);
      if (bytes.byteLength !== (last ? size - index * UPLOAD_PART_BYTES : UPLOAD_PART_BYTES)) {
        uploads.delete(id);
        return { ok: false, stage: 'bad_part' };
      }
      if (!tokens.qKIAYe || !tokens.Ylro7b) {
        uploads.delete(id);
        return { ok: false, stage: 'bootstrap_required', status: 0 };
      }
      const uploadHeaders = {
        'Push-ID': tokens.qKIAYe,
        'X-Tenant-Id': UPLOAD_TENANT_ID,
        'X-Client-Pctx': tokens.Ylro7b,
      };
      // No answer at all counts as a busy server: both are tried again (hollow.rs `upload_once`).
      const request = (url, opts) => fetch(url, opts).catch(e => {
        if (errCode(e, true) !== 'fetch_failed') throw e;
        return { ok: false, status: 408, headers: { get: () => null } };
      });
      if (index === 0 && !resume) {
        const filename = String((a && a.filename) || 'file').replace(/[\r\n]/g, '_');
        while (uploads.size >= UPLOAD_MAX_PENDING) {
          const oldest = uploads.keys().next().value;
          uploads.get(oldest).controller.abort();
          uploads.delete(oldest);
        }
        up = { total, size, controller: new AbortController(), next: -1, touched: now };
        uploads.set(id, up);
        const startRes = await request(UPLOAD_ENDPOINT, {
          signal: up.controller.signal,
          method: 'POST',
          credentials: 'include',
          headers: {
            ...uploadHeaders,
            'X-Goog-Upload-Protocol': 'resumable',
            'X-Goog-Upload-Command': 'start',
            'X-Goog-Upload-Header-Content-Length': String(size),
            'Content-Type': 'application/x-www-form-urlencoded;charset=UTF-8',
          },
          body: `File name: ${filename}`,
        });
        if (!startRes.ok && busy(startRes.status)) {
          uploads.delete(id);
          return { ok: false, stage: 'upload_start', status: startRes.status, retry: true };
        }
        const url = startRes.headers.get('x-goog-upload-url') || '';
        if (!startRes.ok || !url.startsWith(UPLOAD_ENDPOINT)) {
          uploads.delete(id);
          return { ok: false, stage: 'upload_start', status: startRes.status };
        }
        // Every part but the last must be a whole number of the server's chunk size.
        const granularity = Number(startRes.headers.get('x-goog-upload-chunk-granularity') || 0);
        if (total > 1 && granularity > 0 && UPLOAD_PART_BYTES % granularity !== 0) {
          uploads.delete(id);
          return { ok: false, stage: 'upload_granularity', status: startRes.status, granularity };
        }
        up.url = url;
        up.next = 0;
      }
      const start = index * UPLOAD_PART_BYTES;
      let have = start;
      if (resume) {
        // The try before this one may still be going.
        up.controller.abort();
        up.controller = new AbortController();
        up.touched = now;
        const asked = await request(up.url, {
          signal: up.controller.signal,
          method: 'POST',
          credentials: 'include',
          headers: { ...uploadHeaders, 'X-Goog-Upload-Command': 'query' },
        });
        if (!asked.ok && busy(asked.status)) return { ok: false, stage: 'upload_query', status: asked.status, retry: true };
        have = asked.headers.get('x-goog-upload-status') === 'active' ? parseInt(asked.headers.get('x-goog-upload-size-received'), 10) : -1;
        if (!asked.ok || !(have >= start && have <= start + bytes.byteLength)) {
          uploads.delete(id);
          return { ok: false, stage: 'upload_query', status: asked.status };
        }
      }
      const { controller } = up;
      const rest = bytes.subarray(have - start);
      const res = !rest.byteLength && !last ? { ok: true, status: 200 } : await request(up.url, {
        signal: controller.signal,
        method: 'POST',
        credentials: 'include',
        headers: {
          ...uploadHeaders,
          'X-Goog-Upload-Command': !last ? 'upload' : rest.byteLength ? 'upload, finalize' : 'finalize',
          'X-Goog-Upload-Offset': String(have),
          'Content-Type': 'application/x-www-form-urlencoded;charset=utf-8',
        },
        ...(rest.byteLength ? { body: rest } : {}),
      });
      if (up.controller !== controller) return { ok: false, stage: 'superseded', status: 0 };
      if (!res.ok && busy(res.status)) return { ok: false, stage: 'upload_part', status: res.status, retry: true };
      if (!last) {
        if (!res.ok) {
          uploads.delete(id);
          return { ok: false, stage: 'upload_part', status: res.status };
        }
        up.next = index + 1;
        up.touched = Date.now();
        return { ok: true, received: up.next };
      }
      const fileRef = (await res.text()).trim();
      uploads.delete(id);
      if (!res.ok || !fileRef.startsWith('/contrib_service/')) {
        return { ok: false, stage: 'upload_finalize', status: res.status };
      }
      return { ok: true, status: res.status, fileRef, bytes: size };
    }

    case 'upload_abort': {
      const id = String((a && a.uploadId) || '');
      state.uploads?.get(id)?.controller.abort();
      state.uploads?.delete(id);
      return { ok: true };
    }

    case 'fetch_media': {
      // Allowlisted cookie-bearing download for Gemini-generated images (gg-dl / gg) using ?alr=yes
      // so every hop answers 200 text/plain with CORS for gemini.google.com instead of a 302 to *.
      let url = String((a && a.url) || '');
      if (!ALLOWED_MEDIA_STARTS.some(p => url.startsWith(p))) {
        return { ok: false, stage: 'url_not_allowed', status: 0 };
      }
      // Request full-size PNG (=s0) if no size suffix is present on the path.
      const qIdx = url.indexOf('?');
      const pathPart = qIdx >= 0 ? url.slice(0, qIdx) : url;
      const queryPart = qIdx >= 0 ? url.slice(qIdx) : '';
      if (!pathPart.includes('=')) {
        url = pathPart + '=s0' + queryPart;
      }
      for (let hop = 0; hop < 6; hop++) {
        const hopUrl = withAlrYes(url);
        const res = await fetch(hopUrl, { credentials: 'include', redirect: 'follow', signal: AbortSignal.timeout(DOWNLOAD_MS) });
        const mime = (res.headers.get('content-type') || '').trim();
        if (!res.ok) {
          return { ok: false, stage: 'fetch_failed', status: res.status, mime, hop };
        }
        if (mime.toLowerCase().startsWith('text/plain')) {
          const next = (await res.text()).trim();
          if (!ALLOWED_MEDIA_HOP_HOSTS.some(p => next.startsWith(p))) {
            return { ok: false, stage: 'hop_not_allowed', status: res.status, hop };
          }
          url = next;
          continue;
        }
        const buf = new Uint8Array(await res.arrayBuffer());
        if (buf.byteLength > 25 * 1024 * 1024) {
          return { ok: false, stage: 'too_large', status: res.status, mime, bytes: buf.byteLength };
        }
        return {
          ok: true,
          status: res.status,
          mime,
          bytes: buf.byteLength,
          hops: hop + 1,
          base64: bytesToB64(buf),
        };
      }
      return { ok: false, stage: 'too_many_hops', status: 0 };
    }

    case 'saved_answer': {
      // A silent stream can still have a saved answer. Never guess by position,
      // use another candidate, or return a permission card or signed media URL.
      const cid = a?.conversationId, rid = a?.replyId;
      if (!tokens.SNlM0e || !/^c_[0-9a-f]{8,64}$/i.test(cid)) return { state: 'unknown' };
      const read = await readTurns(cid);
      if (!read.turns) return { state: 'unavailable' };
      // The first metadata can lack a reply ID. A root prompt includes its
      // unique card key. Never match a repeated consent answer by text.
      const byId = /^r_[0-9a-f]{8,64}$/i.test(rid);
      const matches = read.turns.filter(t => t?.[0]?.[0] === cid && (byId
        ? t[0][1] === rid
        : typeof a.turnPrompt === 'string' && a.turnPrompt.length > 0 && t?.[2]?.[0]?.[0] === a.turnPrompt));
      const turn = matches.length === 1 ? matches[0] : null;
      const cand = turn?.[3]?.[0]?.[0];
      if (!cand) return { state: 'missing' };
      const text = cand[1]?.[0];
      if (typeof text !== 'string' || !text.trim()) return { state: 'unfinished' };
      if (/^https?:\/\/googleusercontent\.com\/action_card_content\/\S+$/.test(text.trim())) return { state: 'card' };
      if (text.length > 120000 || cand[12]?.[34]?.length || /googleusercontent\.com|upload_id=|x-goog-signature=/i.test(text)) return { state: 'unsupported' };
      // Only the length crosses the page boundary before the candidate is final.
      if (cand[8]?.[0] !== 2) return { state: 'unfinished', chars: text.length };
      return { state: 'answered', text };
    }

    case 'fetch_video': {
      // Read-only: lists the newest turns of one conversation (hNvQHb, as Gemini web reads a chat) and,
      // once the turn's video is ready, downloads it here, so its signed link never leaves the page.
      // Returns the state only: working, ready (with the bytes) or stopped (with Gemini's reason).
      if (!tokens.SNlM0e) return { ok: false, stage: 'bootstrap_required', status: 0 };
      const cid = String((a && a.conversationId) || '');
      const rid = String((a && a.replyId) || '');
      // The opening turn's reply: never the video's, when the video turn's own id is not known.
      const skip = String((a && a.skipReplyId) || '');
      if (!/^c_[0-9a-f]{8,64}$/i.test(cid)) return { ok: false, stage: 'invalid_conversation_id', status: 0 };
      const read = await readTurns(cid);
      if (!read.turns) return read.error;
      const turns = read.turns;
      // Rich content is a list, or an object keyed by field number (index + 1).
      const rich = (cand, i) => { const r = cand && cand[12]; return Array.isArray(r) ? r[i] : r && r[String(i + 1)]; };
      const id = t => (t && t[0] && t[0][1]) || '';
      const turn = rid ? turns.find(t => id(t) === rid) : turns.find(t => id(t) !== skip);
      if (!turn) return { ok: true, state: 'missing', shape: { turns: turns.length } };
      const cands = (turn[3] && turn[3][0]) || [];
      let url = '', working = false, status = 0, reason = '';
      // The finished video's download link, wherever the turn holds it: its place has moved before
      // (gemini-web-api reads candidate[12][59]; live 2026-12-15 it was not there). The thumbnail
      // is an lh3 image, never this host. Only counts go back for diagnostics.
      const DOWNLOAD = /^https:\/\/[a-z0-9-]+\.usercontent\.google\.com\/download\?/;
      const find = (v, depth) => {
        if (url || depth > 40) return;
        if (typeof v === 'string') { if (DOWNLOAD.test(v)) url = v; return; }
        if (v && typeof v === 'object') for (const x of Object.values(v)) find(x, depth + 1);
      };
      for (const cand of cands) {
        find(cand, 0);
        if (rich(cand, 6)?.[0] != null) working = true;
        if (Number.isSafeInteger(cand?.[8]?.[0])) status = cand[8][0];
        if (typeof cand?.[1]?.[0] === 'string') reason = cand[1][0];
      }
      const shape = { turns: turns.length, cands: cands.length, status, working, said: reason.length };
      if (!url) {
        // Status 1 is active. A finished reply (2) can still be rendering unless
        // Gemini explicitly refused the request or reported a generation failure.
        const exhausted = /^(?:you['’]re out of (?:videos|music tracks) for now|you(?:['’]ve| have) reached your (?:video|music) generation limit)\b/i.test(reason.trim());
        const failed = /^(?:the (?:music|video) generation could not be completed|(?:i|we) (?:couldn['’]t|could not|can['’]t|cannot) (?:make|generate|create) (?:a |your |that |the )?(?:music|video)|something went wrong\b.*\btry again)/i.test(reason.trim());
        const going = working || status === 1 || (status === 2 && !exhausted && !failed);
        return { ok: true, state: going ? 'working' : 'stopped', reason: going ? '' : reason.slice(0, 600), shape };
      }
      if (!/^https:\/\/[a-z0-9-]+\.usercontent\.google\.com\/download\?/.test(url)) return { ok: false, stage: 'url_not_allowed', shape };
      const get = () => fetch(url, { credentials: 'include', signal: AbortSignal.timeout(DOWNLOAD_MS) });
      let got = await get();
      if (got.status === 403) {
        // The download host wants a cookie for its own host, which the browser makes when a <video>
        // first loads the link (gemini-web-api devlog, 2026-07-08).
        await new Promise(done => {
          const v = document.createElement('video');
          const end = () => {
            clearTimeout(timer);
            v.onloadedmetadata = v.onerror = null;
            v.removeAttribute('src'); v.load(); done();
          };
          v.muted = true; v.preload = 'metadata';
          const timer = setTimeout(end, 15000);
          v.onloadedmetadata = end; v.onerror = end;
          v.src = url;
        });
        got = await get();
      }
      if (!got.ok) return { ok: false, stage: 'download_failed', status: got.status, shape };
      // Limit bytes while reading, including responses without a length.
      if (!got.body) return { ok: false, stage: 'download_failed', status: got.status, shape };
      const reader = got.body.getReader();
      const parts = [];
      let bytes = 0;
      try {
        for (;;) {
          const { value, done } = await reader.read();
          if (done) break;
          bytes += value.byteLength;
          if (bytes > 100 * 1024 * 1024) {
            await reader.cancel();
            return { ok: false, stage: 'too_large', bytes };
          }
          parts.push(value);
        }
      } finally {
        reader.releaseLock();
      }
      // Small videos (<= 8 MiB) return inline; larger videos stream to Rust in 4 MiB slices
      // via fetch_video_part so V8 never holds a 100 MB Uint8Array + 133 MB base64 + 266 MB JSON simultaneously.
      if (bytes <= 8 * 1024 * 1024) {
        const buf = new Uint8Array(bytes);
        let offset = 0;
        for (const part of parts) { buf.set(part, offset); offset += part.byteLength; }
        parts.length = 0;
        return { ok: true, state: 'ready', bytes, base64: bytesToB64(buf), shape };
      }
      const downloads = (state.videoDownloads ||= new Map());
      sweepVideoDownloads();
      // Keep at most 2 buffered downloads in V8 to bound peak memory even if fetches abort.
      while (downloads.size >= 2) {
        const oldest = downloads.keys().next().value;
        if (oldest === undefined) break;
        downloads.delete(oldest);
      }
      const downloadId = `vd_${hexNonce()}`;
      downloads.set(downloadId, { parts, partOff: 0, remaining: bytes, createdAt: Date.now() });
      return { ok: true, state: 'chunked', downloadId, bytes, shape };
    }

    case 'fetch_video_part': {
      const downloads = state.videoDownloads;
      const id = String((a && a.downloadId) || '');
      const dl = downloads && downloads.get(id);
      if (!dl) return { ok: false, stage: 'missing_download' };
      const take = Math.min(UPLOAD_PART_BYTES, dl.remaining);
      const slice = new Uint8Array(take);
      let written = 0;
      while (written < take && dl.parts.length > 0) {
        const head = dl.parts[0];
        const avail = head.byteLength - dl.partOff;
        const n = Math.min(avail, take - written);
        slice.set(head.subarray(dl.partOff, dl.partOff + n), written);
        written += n;
        dl.partOff += n;
        if (dl.partOff >= head.byteLength) {
          dl.parts.shift();
          dl.partOff = 0;
        }
      }
      dl.remaining -= written;
      const done = dl.remaining <= 0 || dl.parts.length === 0;
      if (done) downloads.delete(id);
      return { ok: true, base64: bytesToB64(slice.subarray(0, written)), bytes: written, done };
    }

    case 'fetch_research_start':
    case 'fetch_research': {
      // Read-only: where a Deep Research run stands, from its chat as Gemini web reads it (live
      // 2026-12-19). While it runs, the reply's rich content 8, field 59 holds the current step and the
      // sites read so far; when done, candidate field 30 holds the report as Markdown with
      // "[cite: N]" marks, and its field 6 the sources each mark stands for.
      if (!tokens.SNlM0e) return { ok: false, stage: 'bootstrap_required', status: 0 };
      const cid = String((a && a.conversationId) || '');
      const rid = String((a && a.replyId) || '');
      if (!/^c_[0-9a-f]{8,64}$/i.test(cid)) return { ok: false, stage: 'invalid_conversation_id', status: 0 };
      if (!/^r_[0-9a-f]{8,64}$/i.test(rid)) return { ok: false, stage: 'invalid_reply_id', status: 0 };
      const read = await readTurns(cid);
      if (!read.turns) return read.error;
      if (step === 'fetch_research_start') {
        // Newest first. Earlier edits of the plan must never count as Start.
        const plan = read.turns.findIndex(t => t?.[0]?.[0] === cid && t[0][1] === rid);
        if (plan === 0) return { ok: true, state: 'plan' };
        const next = read.turns[plan - 1]?.[0];
        if (next?.[0] !== cid || typeof next[1] !== 'string' || !/^r_[0-9a-f]{8,64}$/i.test(next[1])) {
          return { ok: false, stage: 'unconfirmed_start', status: 0 };
        }
        return { ok: true, state: 'running', replyId: next[1] };
      }
      const turn = read.turns.find(t => t && t[0] && t[0][1] === rid);
      if (!turn) return { ok: true, state: 'missing', shape: { turns: read.turns.length } };
      const cand = (turn[3] && turn[3][0] && turn[3][0][0]) || [];
      const status = Number.isSafeInteger(cand?.[8]?.[0]) ? cand[8][0] : 0;
      const doc = Array.isArray(cand[30]) ? cand[30][0] : null;
      const markdown = Array.isArray(doc) && typeof doc[4] === 'string' ? doc[4] : '';
      const shape = { status, doc: Array.isArray(doc) ? doc.length : 0, chars: markdown.length };
      if (markdown.trim()) {
        // Each citation group: [[" [cite: 1, 2]"], [source, ...]] with the sources in the marks'
        // order, a source's [3][0] being [favicon, url, title, ...]. Found wherever field 6 keeps them.
        const sources = new Map();
        const walk = (v, depth) => {
          if (!v || typeof v !== 'object' || depth > 12) return;
          if (Array.isArray(v) && Array.isArray(v[0]) && typeof v[0][0] === 'string' && Array.isArray(v[1])) {
            const m = /^\s*\[cite:\s*([\d,\s]+)\]\s*$/.exec(v[0][0]);
            if (m) {
              const ns = m[1].split(',').map(x => parseInt(x, 10));
              v[1].forEach((src, i) => {
                const info = src && src[3] && src[3][0];
                const url = info && info[1], title = info && info[2];
                if (Number.isInteger(ns[i]) && typeof url === 'string' && /^https?:\/\//i.test(url) && !sources.has(ns[i])) {
                  sources.set(ns[i], [ns[i], url.slice(0, 2000), typeof title === 'string' ? title.slice(0, 300) : '']);
                }
              });
              return;
            }
          }
          for (const x of Object.values(v)) walk(x, depth + 1);
        };
        walk(doc[5], 0);
        return { ok: true, state: 'ready', markdown,
          sources: [...sources.values()].sort((x, y) => x[0] - y[0]), shape };
      }
      // The run's current step ("Researching websites...") and how many different sites it has
      // read: a step holds either a status line at [1] or one site as [favicon, url, title, ...] at [2]
      // (live 2026-12-19: 149 steps, 141 sites, 120 of them different).
      const rich = cand[12] && cand[12]['8'] && cand[12]['8'][58];
      const steps = rich && rich[1] && rich[1][4] && rich[1][4][2];
      let progress = '';
      const sites = new Set();
      if (Array.isArray(steps)) {
        for (const step of steps) {
          const s = step && step[4];
          if (!s) continue;
          if (typeof s[1] === 'string' && s[1].trim()) progress = s[1].trim();
          if (Array.isArray(s[2]) && typeof s[2][1] === 'string' && /^https?:\/\//i.test(s[2][1])) sites.add(s[2][1]);
        }
      }
      const read_sites = sites.size;
      const reason = typeof cand?.[1]?.[0] === 'string' ? cand[1][0] : '';
      // Status 1 is a reply still going and 2 a finished one; the research runs on after the
      // reply that started it (live 2026-12-19). Any other status without a report has ended.
      if (status === 1 || status === 2 || progress) {
        return { ok: true, state: 'working', progress: progress.slice(0, 200), sites: read_sites, shape };
      }
      return { ok: true, state: 'stopped', reason: reason.slice(0, 600), shape };
    }

    case 'fetch_research_plan': {
      // Read-only: the research plan a Deep Research plan turn wrote, from its chat as Gemini web
      // reads it (live 2026-12-20): the candidate's rich content 56 holds the title at [0], the
      // stages at [1] as [n, label, steps?] (the first, "Research Websites", with the numbered
      // steps), the time it expects at [2], and the Start research and Edit plan buttons.
      if (!tokens.SNlM0e) return { ok: false, stage: 'bootstrap_required', status: 0 };
      const cid = String((a && a.conversationId) || '');
      const rid = String((a && a.replyId) || '');
      if (!/^c_[0-9a-f]{8,64}$/i.test(cid)) return { ok: false, stage: 'invalid_conversation_id', status: 0 };
      if (!/^r_[0-9a-f]{8,64}$/i.test(rid)) return { ok: false, stage: 'invalid_reply_id', status: 0 };
      const read = await readTurns(cid);
      if (!read.turns) return read.error;
      const turn = read.turns.find(t => t && t[0] && t[0][1] === rid);
      if (!turn) return { ok: true, state: 'missing', shape: { turns: read.turns.length } };
      const cand = (turn[3] && turn[3][0] && turn[3][0][0]) || [];
      const rich = cand[12] && cand[12][0] && cand[12][0]['56'];
      if (!Array.isArray(rich)) return { ok: true, state: 'none', shape: { keys: cand[12] ? Object.keys(cand[12]).length : 0 } };
      const str = v => (typeof v === 'string' ? v.trim() : '');
      const stages = Array.isArray(rich[1]) ? rich[1] : [];
      const steps = stages.map(st => Array.isArray(st) ? str(st[2]) : '').filter(Boolean).join('\n');
      return { ok: true, state: 'found', title: str(rich[0]).slice(0, 300), plan: steps.slice(0, 20000), eta: str(rich[2]).slice(0, 100),
        shape: { stages: stages.length, chars: steps.length } };
    }

    case 'list_chat_ids': {
      // Read-only (MaZiqc, as Gemini web lists its chats, pinned and not): the active account's chat
      // ids only, never their titles. For the developer-only "delete every chat".
      if (!tokens.SNlM0e) return { ok: false, stage: 'bootstrap_required', status: 0 };
      const ids = new Set();
      for (const pinned of [1, 0]) {
        const qs = new URLSearchParams({ rpcids: 'MaZiqc', 'source-path': '/app', hl: 'en-GB',
          _reqid: String((state.reqId += 100000)), rt: 'c' });
        if (tokens.cfb2h) qs.set('bl', tokens.cfb2h);
        if (tokens.FdrFJe) qs.set('f.sid', tokens.FdrFJe);
        const freq = JSON.stringify([[['MaZiqc', JSON.stringify([100, null, [pinned, null, 1]]), null, 'generic']]]);
        const res = await fetch(`${BATCH_ENDPOINT}?${qs.toString()}`, {
          method: 'POST', credentials: 'include',
          headers: { 'Content-Type': 'application/x-www-form-urlencoded;charset=UTF-8' },
          body: `f.req=${encodeURIComponent(freq)}&at=${encodeURIComponent(tokens.SNlM0e)}&`,
        });
        if (!res.ok) return { ok: false, stage: 'list_failed', status: res.status };
        for (const line of (await res.text()).split('\n')) {
          if (!line.startsWith('[')) continue;
          let rows; try { rows = JSON.parse(line); } catch { continue; }
          for (const row of rows) {
            if (!Array.isArray(row) || row[0] !== 'wrb.fr' || row[1] !== 'MaZiqc' || typeof row[2] !== 'string') continue;
            let body; try { body = JSON.parse(row[2]); } catch { continue; }
            for (const chat of Array.isArray(body && body[2]) ? body[2] : []) {
              const id = Array.isArray(chat) ? chat[0] : null;
              if (typeof id === 'string' && /^c_[0-9a-f]{8,64}$/i.test(id)) ids.add(id);
            }
          }
        }
      }
      // Chats in a notebook are not in that list: each notebook lists its own (as its page does).
      const nbs = await callRpc('CNgdBe', [2, ['en-GB'], 0, null, [2]]);
      for (const nb of Array.isArray(nbs.body) && Array.isArray(nbs.body[2]) ? nbs.body[2] : []) {
        const id = Array.isArray(nb) ? notebookId(nb[0]) : null;
        if (!id) continue;
        const r = await callRpc('MaZiqc', [100, null, [null, null, 1, `notebooks/${id}`, 1]]);
        if (!Array.isArray(r.body)) return { ok: false, stage: 'list_failed', status: r.status };
        for (const chat of Array.isArray(r.body[2]) ? r.body[2] : []) {
          const cid = Array.isArray(chat) ? chat[0] : null;
          if (typeof cid === 'string' && /^c_[0-9a-f]{8,64}$/i.test(cid)) ids.add(cid);
        }
      }
      return { ok: true, ids: [...ids] };
    }

    case 'notebook_matches': {
      // Only ids with this exact name. On recovery only one new, empty notebook can be ours.
      if (!tokens.SNlM0e) return { ok: false, stage: 'bootstrap_required', status: 0 };
      const { name, before } = a || {};
      if (typeof name !== 'string' || !name || name.length > 100) return { ok: false, stage: 'invalid_name', status: 0 };
      const r = await callRpc('CNgdBe', [2, ['en-GB'], 0, null, [2]]);
      const list = notebookList(r);
      if (!list) return { ok: false, stage: 'list_failed', status: r.status };
      const ids = [];
      for (const nb of list) {
        const id = notebookId(nb?.[0]);
        if (!id || typeof nb?.[1]?.[0] !== 'string') return { ok: false, stage: 'list_failed', status: r.status };
        if (nb[1][0] === name && !before?.includes(id)) ids.push(id);
      }
      if (!before) return { ok: true, ids };
      if (ids.length !== 1) return { ok: true, ids: [] };
      const chats = await callRpc('MaZiqc', [100, null, [null, null, 1, `notebooks/${ids[0]}`, 1]]);
      const listed = notebookChats(chats.body);
      if (!listed) return { ok: false, stage: 'list_failed', status: chats.status };
      return { ok: true, ids: listed.length ? [] : ids };
    }

    case 'notebook_exists': {
      if (!tokens.SNlM0e) return { ok: false, stage: 'bootstrap_required', status: 0 };
      const id = notebookId(String((a && a.notebookId) || ''));
      if (!id) return { ok: false, stage: 'invalid_arguments', status: 0 };
      const r = await callRpc('CNgdBe', [2, ['en-GB'], 0, null, [2]]);
      const list = notebookList(r);
      if (!list) return { ok: false, stage: 'list_failed', status: r.status };
      return { ok: true, exists: list.some(nb => Array.isArray(nb) && notebookId(nb[0]) === id) };
    }

    case 'create_notebook': {
      // Dedicated write (oMH3Zd, as Gemini web's New notebook with "Organise your ideas"): one
      // notebook named `name`, no instructions; returns only its id.
      if (!tokens.SNlM0e) return { ok: false, stage: 'bootstrap_required', status: 0 };
      const name = String((a && a.name) || '');
      if (!name || name.length > 100 || /[\u0000-\u001f\u007f]/.test(name)) return { ok: false, stage: 'invalid_name', status: 0 };
      const r = await callRpc('oMH3Zd', [[name, '', null, null, null, null, null, null, 0, null, 1,
        null, null, null, null, null, [2, null, null, null, 1]]]);
      const id = Array.isArray(r.body) ? notebookId(r.body[0]) : null;
      return id && String(r.body[0]).startsWith('notebooks/') ? { ok: true, id } : { ok: false, stage: 'create_failed', status: r.status };
    }

    case 'move_to_notebook': {
      // Dedicated write (MUAZcd with the bot_project_metadata mask, as Gemini web's "Move to
      // notebook"): puts one conversation (c_<hex>) into one notebook. One per request: two in one
      // batch are refused (400, 2026-12-19). Returns only whether Gemini confirmed it.
      if (!tokens.SNlM0e) return { ok: false, stage: 'bootstrap_required', status: 0 };
      const cid = String((a && a.conversationId) || '');
      const nb = notebookId(String((a && a.notebookId) || ''));
      if (!/^c_[0-9a-f]{8,64}$/i.test(cid) || !nb) return { ok: false, stage: 'invalid_arguments', status: 0 };
      const r = await callRpc('MUAZcd', [null, [['bot_id', 'bot_project_metadata']],
        [cid, null, null, null, null, null, null, `notebooks/${nb}`, null, null, null, null, null, [2]]]);
      const ok = Array.isArray(r.body) && Array.isArray(r.body[1]) && r.body[1][0] === cid;
      if (ok) return { ok: true };
      // Deleted on Gemini's page (checked live 2026-12-20). A missing notebook says only [13], yet
      // Gemini still files the chat under that id, out of every list, until it moves again.
      if (r.error === 5 && r.reason === 1201) return { ok: false, stage: 'conversation_gone', status: r.status };
      return { ok: false, stage: 'move_failed', status: r.status, error: r.error };
    }

    case 'delete_notebook': {
      // Dedicated write (Nwkn9, as Gemini web's "Delete notebook everywhere"): deletes one notebook
      // with its chats, when its project is removed in Progravity. Gemini
      // answers [] when deleted; a notebook already gone gets the same error as an outage (13, 1160).
      if (!tokens.SNlM0e) return { ok: false, stage: 'bootstrap_required', status: 0 };
      const nb = notebookId(String((a && a.notebookId) || ''));
      if (!nb) return { ok: false, stage: 'invalid_arguments', status: 0 };
      // Never cascade a project deletion to a chat that stayed behind after a move.
      const chats = await callRpc('MaZiqc', [100, null, [null, null, 1, `notebooks/${nb}`, 1]]);
      const listed = notebookChats(chats.body);
      if (!listed) return { ok: false, stage: 'list_failed', status: chats.status };
      if (listed.length) return { ok: true, occupied: true };
      const r = await callRpc('Nwkn9', [`notebooks/${nb}`]);
      if (r.error === null && Array.isArray(r.body)) return { ok: true };
      return { ok: false, stage: 'delete_failed', status: r.status, error: r.error };
    }

    case 'delete_failed_chat': {
      // Dedicated narrow allowlist for GzXR5e: deletes one conversation ID (c_<hex>) in the active
      // account: a failed attempt Progravity made, a video's own chat,
      // a chat the user deleted in Progravity, or, in developer mode only, every chat.
      if (!tokens.SNlM0e) return { ok: false, stage: 'bootstrap_required', status: 0 };
      const cid = String((a && a.conversationId) || '');
      if (!/^c_[0-9a-f]{8,64}$/i.test(cid)) {
        return { ok: false, stage: 'invalid_conversation_id', status: 0 };
      }
      const reqId = (state.reqId += 100000);
      const qs = new URLSearchParams({
        rpcids: 'GzXR5e',
        'source-path': '/app',
        hl: 'en-GB',
        _reqid: String(reqId),
        rt: 'c',
      });
      if (tokens.cfb2h) qs.set('bl', tokens.cfb2h);
      if (tokens.FdrFJe) qs.set('f.sid', tokens.FdrFJe);
      const freq = JSON.stringify([[['GzXR5e', JSON.stringify([cid]), null, 'generic']]]);
      const body = `f.req=${encodeURIComponent(freq)}&at=${encodeURIComponent(tokens.SNlM0e)}&`;
      const res = await fetch(`${BATCH_ENDPOINT}?${qs.toString()}`, {
        method: 'POST',
        credentials: 'include',
        headers: { 'Content-Type': 'application/x-www-form-urlencoded;charset=UTF-8' },
        body,
      });
      // Check for the expected GzXR5e wrb.fr frame, then discard raw body.
      let ok = false;
      try {
        const txt = await res.text();
        ok = res.ok && txt.includes('["wrb.fr","GzXR5e","[]"');
      } catch {}
      return { ok, status: res.status };
    }

    case 'fetch_usage': {
      // Dedicated narrow read-only allowlist for Gemini's GraphQL usage limits query
      // (fixed endpoint + fixed query_signature + fixed variables; returns only parsed pools).
      const qs = new URLSearchParams({
        query_signature: USAGE_QUERY_SIGNATURE,
        variables: USAGE_VARIABLES,
      });
      const res = await fetch(`${USAGE_GRAPHQL_ENDPOINT}?${qs.toString()}`, {
        method: 'GET',
        credentials: 'include',
        headers: { Accept: 'application/json' },
      });
      if (!res.ok) return { ok: false, status: res.status };
      const raw = await res.json();
      const first = Array.isArray(raw) ? raw[0] : raw;
      const pools = first?.data?.viewer?.if_can_see_usage_limits?.rpcs?.getUsageInfo?.pools;
      if (!Array.isArray(pools)) {
        return { ok: false, status: res.status, stage: 'missing_pools' };
      }
      const fmtReset = (iso, withDate) => {
        if (!iso) return '';
        const d = new Date(iso);
        if (Number.isNaN(d.getTime())) return '';
        const hm = d.toLocaleTimeString([], { hour: 'numeric', minute: '2-digit', hour12: false });
        if (!withDate) return hm;
        const day = d.toLocaleDateString('en-GB', { day: 'numeric', month: 'short' });
        return `${day} at ${hm}`;
      };
      const toPart = (p, withDate) => ({
        used: typeof p.percentageUsed === 'number' ? Math.round(p.percentageUsed * 100) : -1,
        resets: fmtReset(p.gxu?.windowRefreshesAt, withDate),
        reset_at: Date.parse(p.gxu?.windowRefreshesAt ?? '') || null,
      });
      const fiveH = pools.find(p => p && p.poolType === 'GXU_FIVE_HOURLY');
      const weekly = pools.find(p => p && p.poolType === 'GXU_WEEKLY');
      if (!fiveH) return { ok: false, status: res.status, stage: 'missing_five_hourly' };
      return {
        ok: true,
        status: res.status,
        current: toPart(fiveH, false),
        weekly: weekly ? toPart(weekly, true) : null,
      };
    }

    case 'botguard_status': {
      const t0 = Date.now();
      const salt = hexNonce();
      const bgRes = await getBotguardToken('test', salt, '');
      return {
        ok: bgRes.ok,
        ready: !!(state.bg && state.bg.ready),
        tokenLen: bgRes.token ? bgRes.token.length : 0,
        hasBangPrefix: !!(bgRes.token && bgRes.token.startsWith('!')),
        hasServerToken: !!tokens.PI9WOb,
        serverTokenLen: tokens.PI9WOb ? tokens.PI9WOb.length : 0,
        bundleCount: Array.isArray(state.bgBundleUrls) ? state.bgBundleUrls.length : 0,
        logCount: (state.bg && state.bg.logCount) || 0,
        hookCount: (state.bg && state.bg.hookCount) || 0,
        stage: bgRes.stage,
        elapsedMs: Date.now() - t0,
      };
    }

    default:
      throw new Error('unknown_step');
  }
};
const pg = (window.__pgHollow ||= { tokens: {}, streams: new Map(), reqId: 100000 });
if (!pg.run) Object.defineProperty(pg, 'run', { value: runStep });
return runStep;
})()
