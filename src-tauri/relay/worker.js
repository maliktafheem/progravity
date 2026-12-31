// Progravity relay: a stable public address for the app's own MCP and sign-in server,
// on the user's Cloudflare account. The app keeps one WebSocket to the Relay object; each public
// request goes to the app over it, and the app's answer comes back. The app uploads this file
// (src-tauri/src/relay.rs).
import { DurableObject } from 'cloudflare:workers';

const paths = new Set(['/connect', '/mcp', '/token', '/authorize', '/.well-known/oauth-protected-resource',
  '/.well-known/oauth-protected-resource/mcp', '/.well-known/oauth-authorization-server', '/.well-known/openid-configuration']);
const maxBody = 2 << 20; // matches axum's request body limit
const maxForm = 16 * 1024; // anything but a call with an accepted credential
const maxTarget = 8 * 1024;
// Calls with a credential the app accepted have slots of their own: 8 bodies being read and 8 calls
// waiting for the app. Everyone else on the internet shares 4 and 4, at most 2 bodies per address,
// so they can never hold a slot a Gemini turn needs. The app serves both together (relay.rs SLOTS).
const slots = 8;
const strangerSlots = 4;
const strangerReads = 2;
const uploadDeadline = 15000; // matches the app's BODY_TIMEOUT
const formDeadline = 5000;
// Cloudflare closes a connection now and then, and the app is back about two seconds later. A call the app has
// already taken waits so long for its answer over the next connection, and an accepted call that comes meanwhile
// waits so long for that connection. Nothing is sent to the app twice.
const bridge = 10000;
const arrival = 5000;
const BYE = 'bye'; // the app closes this connection on purpose
const TOO_SLOW = Symbol('too slow');
// Failed sign-ins per client address (CF-Connecting-IP): more than `failLimit` in a minute gets 429
// until the minute ends. Kept in this Durable Object's memory: every request reaches the one
// "app" object, and a Durable Object has one active instance, so the count is exact while it is in
// memory; it starts again after the object is evicted, which only happens when it is idle
// (https://developers.cloudflare.com/durable-objects/reference/in-memory-state/). Cloudflare's
// rate-limiting binding is approximate per location and counts every call, not only failures
// (https://developers.cloudflare.com/workers/runtime-apis/bindings/rate-limit/).
const failLimit = 20;
const failWindow = 60000;
const maxClients = 4096;
// Credentials the app accepted recently (SHA-256 of the Authorization header, never the value):
// a request carrying one is never limited, so a Gemini turn from a busy address keeps working.
// Any other credential is first sent to the app without its body: the app checks the credential
// before the body, so a stranger's body never leaves Cloudflare. The newest few are kept with the
// app's connection, where they outlast this object going to sleep between calls.
const maxAccepted = 64;
const keptAccepted = 8;

export default {
  fetch(req, env) {
    if (!paths.has(new URL(req.url).pathname)) return new Response(null, { status: 404 });
    return env.RELAY.get(env.RELAY.idFromName('app')).fetch(req);
  },
};

// Headers that belong to one hop, or that Cloudflare adds.
const HOP = new Set(['host', 'connection', 'upgrade', 'keep-alive', 'content-length', 'transfer-encoding',
  'proxy-authenticate', 'proxy-authorization', 'te', 'trailer', 'forwarded', 'x-real-ip']);
const forwarded = headers => {
  const connection = new Set((headers.get('connection') || '').toLowerCase().split(',').map(k => k.trim()));
  return [...headers].filter(([k]) => !HOP.has(k) && !connection.has(k) && !k.startsWith('cf-') && !k.startsWith('x-forwarded'));
};

// A failed sign-in: the app refused the credential (401, 403), or a token request was refused
// (400 is OAuth's invalid_grant).
const failedAuth = (path, status) => status === 401 || status === 403 || (path === '/token' && status === 400);

const digest = async value => {
  const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(value)));
  return Array.from(hash, b => b.toString(16).padStart(2, '0')).join('');
};

const equal = (a, b) => {
  const x = new TextEncoder().encode(a), y = new TextEncoder().encode(b);
  return x.byteLength === y.byteLength && crypto.subtle.timingSafeEqual(x, y);
};

async function readBody(reader, limit) {
  if (!reader) return '';
  const decoder = new TextDecoder('utf-8', { fatal: true });
  let body = '', bytes = 0;
  while (reader) {
    const { done, value } = await reader.read();
    if (done) break;
    bytes += value.byteLength;
    if (bytes > limit) return null;
    body += decoder.decode(value, { stream: true });
  }
  return body + decoder.decode();
}

export class Relay extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.waiting = new Map(); // request id -> { conn, done, known, address, uploading }
    this.asking = new Map(); // hash of a credential the app is being asked about -> its answer
    this.uploadDeadline = uploadDeadline;
    this.formDeadline = formDeadline;
    this.bridge = bridge;
    this.arrival = arrival;
    this.lost = 0; // when the app's connection broke off, 0 while it stands or after a goodbye
    this.returned = new Set(); // calls that wait for the next connection
    this.failures = new Map(); // client address -> { start, count }, oldest first
    this.accepted = new Set(); // hashes of accepted Authorization headers, oldest first
    this.now = () => Date.now();
    // The app's heartbeat, answered without waking this object.
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair('ping', 'pong'));
  }

  async fetch(req) {
    const url = new URL(req.url);
    // The connector uses server-to-server HTTP and a top-level OAuth navigation.
    if (req.headers.has('origin')) return new Response(null, { status: 403 });
    const target = url.pathname + url.search;
    if (target.length > maxTarget) return new Response(null, { status: 414 });
    const address = req.headers.get('cf-connecting-ip') || '';
    const authorization = req.headers.get('authorization');
    if (url.pathname === '/connect') {
      if (req.headers.get('upgrade')?.toLowerCase() !== 'websocket') return new Response('Expected a WebSocket.', { status: 426 });
      if (!this.env.SECRET || !equal(authorization || '', `Bearer ${this.env.SECRET}`)) {
        return this.limited(address) || this.failed(address, new Response('Forbidden.', { status: 403 }));
      }
      // One app at a time: a new connection replaces the old one and gives the answers still open.
      const old = this.ctx.getWebSockets();
      const { 0: client, 1: server } = new WebSocketPair();
      const conn = crypto.randomUUID();
      this.ctx.acceptWebSocket(server);
      server.serializeAttachment({ conn });
      for (const w of this.waiting.values()) w.conn = conn;
      for (const ws of old) ws.close(1000, 'replaced');
      this.lost = 0;
      for (const go of this.returned) go(server);
      this.returned.clear();
      return new Response(null, {
        status: 101, webSocket: client, headers: { 'X-Progravity-Relay-Version': this.env.RELAY_VERSION },
      });
    }
    // Only the MCP handler validates the forwarded bearer credential.
    const mcp = url.pathname === '/mcp' && req.method === 'POST';
    const credential = mcp && authorization ? await digest(authorization) : null;
    let ws = this.socket();
    if (!this.accepted.size) for (const hash of ws?.deserializeAttachment()?.accepted ?? []) this.accepted.add(hash);
    let known = !!credential && this.accepted.has(credential);
    if (!known) {
      const limited = this.limited(address);
      if (limited) return limited;
    }
    if (!ws && known) ws = await this.next();
    if (!ws) return new Response('Progravity is not running.', { status: 503 });
    const reader = req.body?.getReader();
    const call = { ws, address, method: req.method, path: target, headers: forwarded(req.headers) };
    const refused = m => {
      if (credential && this.accepted.delete(credential)) this.keepAccepted(ws);
      return this.failed(address, this.response(m));
    };
    try {
      // The app's own answer to a call without a credential.
      if (mcp && !authorization) return refused({ status: 401, headers: [['www-authenticate',
        `Bearer resource_metadata="${url.origin}/.well-known/oauth-protected-resource/mcp"`]] });
      if (credential && !known) {
        // Calls that arrive together ask once.
        let asked = this.asking.get(credential);
        if (!asked) {
          asked = this.ask({ ...call, known: false }).finally(() => this.asking.delete(credential));
          this.asking.set(credential, asked);
        }
        const m = await asked;
        if (failedAuth(url.pathname, m.status)) return refused(m);
        // An accepted credential gets past the check and fails on the empty body.
        if (m.status !== 200 && m.status !== 400) return this.response(m);
        this.accept(credential, ws);
        known = true;
      }
      const limit = known ? maxBody : maxForm;
      if (Number(req.headers.get('content-length')) > limit) return new Response(null, { status: 413 });
      const m = await this.ask({ ...call, known, reader, limit });
      if (failedAuth(url.pathname, m.status)) return refused(m);
      if (credential && m.status < 400) this.accept(credential, ws);
      // A stranger's body that never ends counts like a wrong credential.
      return m.status === 408 && !known ? this.failed(address, this.response(m)) : this.response(m);
    } finally {
      // Only the request's own handler can cancel its stream.
      try { reader?.cancel()?.catch(() => {}); } catch {}
    }
  }

  // Send one request to the app, with the body `reader` gives (none: an empty one), and give its
  // answer: { status, headers, body }.
  async ask({ ws, known, address, method, path, headers, reader, limit }) {
    const calls = known ? slots : strangerSlots;
    const busy = { status: 503, body: 'Relay busy.' };
    if (this.count(w => w.known === known && w.uploading === !!reader) >= calls) return busy;
    if (reader && !known && this.count(w => !w.known && w.uploading && w.address === address) >= strangerReads) return busy;
    const id = crypto.randomUUID();
    const { conn } = ws.deserializeAttachment();
    let done;
    const answer = new Promise(resolve => { done = resolve; });
    this.waiting.set(id, { conn, done, known, address, uploading: !!reader });
    const timer = setTimeout(() => {
      this.finish(id, { status: 504, body: 'The app did not answer in time.' });
    }, 120000);
    let stall;
    try {
      let body = '';
      if (reader) {
        // A deadline, a timeout or a disconnect must end even a stalled upload.
        const deadline = new Promise(resolve => {
          stall = setTimeout(() => resolve(TOO_SLOW), known ? this.uploadDeadline : this.formDeadline);
        });
        body = await Promise.race([readBody(reader, limit), answer, deadline]);
        clearTimeout(stall);
        if (!this.waiting.has(id)) return await answer;
        if (body === TOO_SLOW) return { status: 408 };
        if (body === null) return { status: 413 };
        if (this.count(w => w.known === known && !w.uploading) >= calls) return busy;
        this.waiting.get(id).uploading = false;
      }
      // Never replay a write, command or token exchange.
      try {
        // The body can have taken longer than the connection lasted.
        if (ws.readyState !== WebSocket.OPEN) ws = this.socket() ?? ws;
        if (ws.readyState === WebSocket.OPEN) {
          this.waiting.get(id).conn = ws.deserializeAttachment().conn;
          ws.send(JSON.stringify({ id, method, path, headers, body }));
          return await answer;
        }
      } catch {}
      return { status: 502, body: 'The app disconnected.' };
    } catch {
      return { status: 400 };
    } finally {
      clearTimeout(timer);
      clearTimeout(stall);
      this.waiting.delete(id);
    }
  }

  // 429 while `address` has used up its failed sign-ins for this minute.
  limited(address) {
    const entry = this.failures.get(address);
    if (!entry) return null;
    const left = entry.start + failWindow - this.now();
    if (left <= 0) { this.failures.delete(address); return null; }
    if (entry.count < failLimit) return null;
    return new Response('Too many failed sign-ins. Try again later.', {
      status: 429, headers: { 'Retry-After': String(Math.ceil(left / 1000)) },
    });
  }

  failed(address, res) {
    const now = this.now();
    let entry = this.failures.get(address);
    if (!entry || now - entry.start >= failWindow) {
      this.failures.delete(address);
      if (this.failures.size >= maxClients) {
        for (const [key, old] of this.failures) if (now - old.start >= failWindow) this.failures.delete(key);
        // Still full: the oldest window goes first.
        if (this.failures.size >= maxClients) this.failures.delete(this.failures.keys().next().value);
      }
      entry = { start: now, count: 0 };
      this.failures.set(address, entry);
    }
    entry.count++;
    return res;
  }

  accept(credential, ws) {
    const newest = [...this.accepted].at(-1) === credential;
    this.accepted.delete(credential);
    this.accepted.add(credential);
    if (this.accepted.size > maxAccepted) this.accepted.delete(this.accepted.values().next().value);
    if (!newest) this.keepAccepted(ws);
  }

  keepAccepted(ws) {
    try { ws.serializeAttachment({ ...ws.deserializeAttachment(), accepted: [...this.accepted].slice(-keptAccepted) }); } catch {}
  }

  count(matches) {
    let n = 0;
    for (const w of this.waiting.values()) if (matches(w)) n++;
    return n;
  }

  finish(id, res) {
    const w = this.waiting.get(id);
    if (!w) return;
    this.waiting.delete(id);
    w.done(res);
  }

  response(m) {
    const status = Number.isInteger(m.status) && m.status >= 200 && m.status <= 599 ? m.status : 502;
    const empty = [204, 205, 304].includes(status) || !m.body;
    try {
      return new Response(empty ? null : m.body, { status, headers: forwarded(new Headers(m.headers)) });
    } catch {
      return new Response('Invalid app response.', { status: 502 });
    }
  }

  webSocketMessage(ws, msg) {
    if (msg === BYE) { this.left = ws.deserializeAttachment()?.conn; return; }
    let m;
    try { m = JSON.parse(msg); } catch { return; }
    // Unknown, already answered, or sent to another connection: dropped.
    const waiting = this.waiting.get(m?.id);
    if (!waiting || waiting.conn !== ws.deserializeAttachment()?.conn) return;
    this.finish(m.id, m);
  }

  webSocketClose(ws) { this.drop(ws); }
  webSocketError(ws) { this.drop(ws); }

  socket() { return this.ctx.getWebSockets().find(w => w.readyState === WebSocket.OPEN); }

  // The app's next connection, when the last one broke off a moment ago.
  next() {
    const left = this.lost + this.arrival - this.now();
    if (!this.lost || left <= 0 || this.returned.size >= slots) return;
    return new Promise(resolve => {
      const go = ws => { clearTimeout(timer); resolve(ws); };
      const timer = setTimeout(() => { this.returned.delete(go); resolve(); }, left);
      this.returned.add(go);
    });
  }

  drop(ws) {
    const conn = ws.deserializeAttachment()?.conn;
    const end = () => {
      for (const [id, w] of this.waiting) {
        if (w.conn === conn) this.finish(id, { status: 502, body: 'The app disconnected.' });
      }
    };
    if (this.left === conn) return end();
    if (!this.socket()) this.lost = this.now();
    if ([...this.waiting.values()].some(w => w.conn === conn)) setTimeout(end, this.bridge);
  }
}
