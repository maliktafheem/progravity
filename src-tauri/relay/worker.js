// Progravity relay: a stable public address for the app's own MCP and sign-in server,
// on the user's Cloudflare account. The app keeps one WebSocket to the Relay object; each public
// request goes to the app over it, and the app's answer comes back. The app uploads this file
// (src-tauri/src/relay.rs); design: docs/research/stable-address.md.
import { DurableObject } from 'cloudflare:workers';

const paths = new Set(['/connect', '/mcp', '/token', '/authorize', '/.well-known/oauth-protected-resource',
  '/.well-known/oauth-protected-resource/mcp', '/.well-known/oauth-authorization-server', '/.well-known/openid-configuration']);
const maxBody = 2 << 20; // matches axum's request body limit
const maxTarget = 8 * 1024;
// Uploads and calls waiting for the app have their own 8 slots, so slow or stalled uploads from
// anyone on the internet free their slot in 15 s and never hold a slot an app call needs.
const slots = 8;
const uploadDeadline = 15000; // matches the app's BODY_TIMEOUT
const TOO_SLOW = Symbol('too slow');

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
    this.waiting = new Map(); // request id -> { conn, done, uploading }
    this.uploadDeadline = uploadDeadline;
    // The app's heartbeat, answered without waking this object.
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair('ping', 'pong'));
  }

  async fetch(req) {
    const url = new URL(req.url);
    // The connector uses server-to-server HTTP and a top-level OAuth navigation.
    if (req.headers.has('origin')) return new Response(null, { status: 403 });
    const target = url.pathname + url.search;
    if (target.length > maxTarget) return new Response(null, { status: 414 });
    if (url.pathname === '/connect') {
      if (req.headers.get('upgrade')?.toLowerCase() !== 'websocket') return new Response('Expected a WebSocket.', { status: 426 });
      if (!this.env.SECRET || !equal(req.headers.get('authorization') || '', `Bearer ${this.env.SECRET}`)) return new Response('Forbidden.', { status: 403 });
      // One app at a time: a new connection replaces the old one.
      for (const old of this.ctx.getWebSockets()) old.close(1000, 'replaced');
      const { 0: client, 1: server } = new WebSocketPair();
      this.ctx.acceptWebSocket(server);
      server.serializeAttachment({ conn: crypto.randomUUID() });
      return new Response(null, {
        status: 101, webSocket: client, headers: { 'X-Progravity-Relay-Version': this.env.RELAY_VERSION },
      });
    }
    const ws = this.ctx.getWebSockets().find(w => w.readyState === WebSocket.OPEN);
    if (!ws) return new Response('Progravity is not running.', { status: 503 });
    if (this.count(true) >= slots) return new Response('Relay busy.', { status: 503 });
    const limit = url.pathname === '/token' ? 16 * 1024 : maxBody;
    if (Number(req.headers.get('content-length')) > limit) return new Response(null, { status: 413 });
    const id = crypto.randomUUID();
    const conn = ws.deserializeAttachment().conn;
    const reader = req.body?.getReader();
    let done;
    const answer = new Promise(resolve => { done = resolve; });
    this.waiting.set(id, { conn, done, uploading: true });
    const timer = setTimeout(() => {
      this.finish(id, { status: 504, body: 'The app did not answer in time.' });
    }, 120000);
    let stall;
    const deadline = new Promise(resolve => { stall = setTimeout(() => resolve(TOO_SLOW), this.uploadDeadline); });
    try {
      // A deadline, a timeout or a disconnect must end even a stalled upload.
      const body = await Promise.race([readBody(reader, limit), answer, deadline]);
      clearTimeout(stall);
      if (!this.waiting.has(id)) return this.response(await answer);
      if (body === TOO_SLOW) return new Response(null, { status: 408 });
      if (body === null) return new Response(null, { status: 413 });
      if (this.count(false) >= slots) return new Response('Relay busy.', { status: 503 });
      this.waiting.get(id).uploading = false;
      // Never replay a write, command or token exchange.
      try {
        if (ws.readyState === WebSocket.OPEN) {
          ws.send(JSON.stringify({ id, method: req.method, path: target, headers: forwarded(req.headers), body }));
          return this.response(await answer);
        }
      } catch {}
      return new Response('The app disconnected.', { status: 502 });
    } catch {
      return new Response(null, { status: 400 });
    } finally {
      clearTimeout(timer);
      clearTimeout(stall);
      this.waiting.delete(id);
      // Only the request's own handler can cancel its stream.
      try { reader?.cancel()?.catch(() => {}); } catch {}
    }
  }

  count(uploading) {
    let n = 0;
    for (const w of this.waiting.values()) if (w.uploading === uploading) n++;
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
    let m;
    try { m = JSON.parse(msg); } catch { return; }
    // Unknown, already answered, or sent to another connection: dropped.
    const waiting = this.waiting.get(m?.id);
    if (!waiting || waiting.conn !== ws.deserializeAttachment()?.conn) return;
    this.finish(m.id, m);
  }

  webSocketClose(ws) { this.drop(ws); }
  webSocketError(ws) { this.drop(ws); }

  drop(ws) {
    const conn = ws.deserializeAttachment()?.conn;
    for (const [id, w] of this.waiting) {
      if (w.conn === conn) this.finish(id, { status: 502, body: 'The app disconnected.' });
    }
  }
}
