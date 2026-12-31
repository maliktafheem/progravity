import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import test from 'node:test';

// Only the Workers host objects are mocked. Fetch, Headers and streams are Node's implementations.
registerHooks({
  resolve(name, ctx, next) {
    if (name === 'cloudflare:workers') return {
      url: 'data:text/javascript,export class DurableObject { constructor(ctx, env) { this.ctx = ctx; this.env = env } }',
      shortCircuit: true,
    };
    const result = next(name, ctx);
    return name === './worker.js' ? { ...result, format: 'module' } : result;
  },
});
globalThis.WebSocketRequestResponsePair = class {};
const { Relay, default: worker } = await import('./worker.js');

function fixture(send) {
  const ws = { readyState: WebSocket.OPEN, deserializeAttachment: () => ({ conn: 'one' }), send };
  const relay = new Relay({ getWebSockets: () => [ws], setWebSocketAutoResponse() {} }, {});
  return { relay, ws };
}

// Mark a credential as one the app accepted.
const accepted = async (relay, value) => relay.accept(
  Buffer.from(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(value))).toString('hex'));

test('relay preserves UTF-8 and redirect headers and drops wrong-connection replies', async () => {
  const bytes = new TextEncoder().encode('✓');
  const body = new ReadableStream({ start(c) { c.enqueue(bytes.slice(0, 1)); c.enqueue(bytes.slice(1)); c.close(); } });
  const { relay, ws } = fixture(msg => {
    const { id, body, headers } = JSON.parse(msg);
    assert.equal(body, '✓');
    assert.equal(headers.some(([k]) => k === 'x-private'), false);
    relay.webSocketMessage({ deserializeAttachment: () => ({ conn: 'old' }) }, JSON.stringify({ id, status: 500 }));
    relay.webSocketMessage(ws, JSON.stringify({ id, status: 302, headers: [['location', '/complete']] }));
  });
  const res = await relay.fetch(new Request('https://relay.test/token', {
    method: 'POST', body, duplex: 'half', headers: { connection: 'x-private', 'x-private': 'hop' },
  }));
  assert.equal(res.status, 302);
  assert.equal(res.headers.get('location'), '/complete');
  assert.equal(relay.waiting.size, 0);
});

test('relay bounds streamed bodies and releases failed sends and disconnected uploads', async () => {
  const { relay, ws } = fixture(() => { throw new Error('closed'); });
  const request = body => new Request('https://relay.test/mcp', { method: 'POST', body, duplex: 'half', headers: { authorization: 'Bearer good' } });
  await accepted(relay, 'Bearer good');
  assert.equal((await relay.fetch(request(new Uint8Array((2 << 20) + 1)))).status, 413);
  assert.equal((await relay.fetch(request(''))).status, 502);
  assert.equal(relay.waiting.size, 0);
  const pending = Array.from({ length: 8 }, () => relay.fetch(request(new ReadableStream())));
  assert.equal((await relay.fetch(request(''))).status, 503);
  relay.bridge = 5;
  relay.drop(ws);
  for (const res of await Promise.all(pending)) assert.equal(res.status, 502);
  assert.equal((await worker.fetch(new Request('https://relay.test/unknown'), {})).status, 404);
});

test('relay rejects browser origins and oversized queries before forwarding, and accepts bodyless navigation', async () => {
  let forwarded = 0;
  const { relay, ws } = fixture(msg => {
    const { id, body, path } = JSON.parse(msg);
    assert.equal(path, '/authorize?client_id=example');
    assert.equal(body, '');
    forwarded++;
    relay.webSocketMessage(ws, JSON.stringify({ id, status: 303, headers: [['location', '/complete']] }));
  });
  for (const path of ['mcp', 'authorize', 'token', 'connect']) {
    for (const origin of ['https://untrusted.example', 'null']) {
      const res = await relay.fetch(new Request(`https://relay.test/${path}`, { headers: { origin, connection: 'origin' } }));
      assert.equal(res.status, 403);
    }
  }
  assert.equal((await relay.fetch(new Request(`https://relay.test/authorize?state=${'a'.repeat(8192)}`))).status, 414);
  const oversizeForm = new Request('https://relay.test/token', { method: 'POST', body: 'a'.repeat(16 * 1024 + 1) });
  assert.equal((await relay.fetch(oversizeForm)).status, 413);
  assert.equal(forwarded, 0);
  assert.equal((await relay.fetch(new Request('https://relay.test/authorize?client_id=example'))).status, 303);
  assert.equal(forwarded, 1);
});

test('relay ends stalled uploads at the deadline and keeps upload and app-call slots apart', async () => {
  const answers = [];
  const { relay, ws } = fixture(msg => answers.push(JSON.parse(msg).id));
  // Long enough that a slow computer still has all eight open when the ninth comes.
  relay.uploadDeadline = 1000;
  const request = body => new Request('https://relay.test/mcp', { method: 'POST', body, duplex: 'half', headers: { authorization: 'Bearer good' } });
  await accepted(relay, 'Bearer good');
  // Eight calls the app has not answered yet.
  const calls = Array.from({ length: 8 }, () => relay.fetch(request('{}')));
  while (answers.length < 8) await new Promise(r => setTimeout(r, 1));
  // Eight stalled uploads still get their own slots, and end at the deadline.
  const stalled = Array.from({ length: 8 }, () => relay.fetch(request(new ReadableStream())));
  assert.equal((await relay.fetch(request(new ReadableStream()))).status, 503, 'upload slots are full');
  for (const res of await Promise.all(stalled)) assert.equal(res.status, 408);
  assert.equal(relay.count(w => w.uploading), 0, 'a stalled upload frees its slot');
  assert.equal(relay.failures.size, 0, 'a slow accepted call is no failed sign-in');
  assert.equal((await relay.fetch(request('{}'))).status, 503, 'app-call slots are still full');
  for (const id of answers) relay.webSocketMessage(ws, JSON.stringify({ id, status: 200, body: 'ok' }));
  for (const res of await Promise.all(calls)) assert.equal(res.status, 200);
  assert.equal(relay.waiting.size, 0);
});

test('relay limits failed sign-ins per address, never accepted credentials, and resets each minute', async () => {
  let time = 1_000_000;
  const { relay, ws } = fixture(msg => {
    const { id, headers } = JSON.parse(msg);
    const auth = headers.find(([k]) => k === 'authorization')?.[1];
    relay.webSocketMessage(ws, JSON.stringify({ id, status: auth === 'Bearer good' ? 200 : 401, body: '' }));
  });
  relay.now = () => time;
  const call = (ip, auth) => relay.fetch(new Request('https://relay.test/mcp', {
    method: 'POST', body: '{}', headers: { 'cf-connecting-ip': ip, ...(auth ? { authorization: auth } : {}) },
  }));
  // The app accepts this credential once, from a busy address.
  assert.equal((await call('203.0.113.7', 'Bearer good')).status, 200);
  // Under the limit: twenty failures reach the app and get its own answer.
  for (let i = 0; i < 20; i++) assert.equal((await call('203.0.113.7', `Bearer guess${i}`)).status, 401);
  // Over the limit: refused before the app, with how long to wait.
  const limited = await call('203.0.113.7', 'Bearer guess');
  assert.equal(limited.status, 429);
  assert.equal(limited.headers.get('retry-after'), '60');
  assert.equal((await call('203.0.113.7')).status, 429, 'no credential is limited too');
  // An accepted credential from the same address is never limited.
  assert.equal((await call('203.0.113.7', 'Bearer good')).status, 200);
  // Another address is not affected.
  assert.equal((await call('198.51.100.2', 'Bearer guess')).status, 401);
  // Wrong /connect secrets count as failed sign-ins; the right one is never limited.
  relay.env.SECRET = 'app-secret';
  const connect = (ip, secret) => relay.fetch(new Request('https://relay.test/connect', {
    headers: { upgrade: 'websocket', 'cf-connecting-ip': ip, authorization: `Bearer ${secret}` },
  }));
  assert.equal((await connect('203.0.113.7', 'wrong')).status, 429);
  time += 30_000;
  assert.equal((await call('203.0.113.7', 'Bearer guess')).headers.get('retry-after'), '30');
  // The window resets: the address gets its twenty tries again.
  time += 30_000;
  assert.equal((await call('203.0.113.7', 'Bearer guess')).status, 401);
  assert.equal(relay.failures.get('203.0.113.7').count, 1);
  assert.equal(relay.waiting.size, 0);
  // Only a hash of an accepted credential is kept, never the value.
  assert.equal(JSON.stringify([...relay.accepted]).includes('good'), false);
});

test('only current MCP credentials qualify for the sign-in limit exemption', async () => {
  let status = 200;
  const { relay, ws } = fixture(msg => {
    relay.webSocketMessage(ws, JSON.stringify({ id: JSON.parse(msg).id, status }));
  });
  const send = path => relay.fetch(new Request(`https://relay.test${path}`, {
    method: path === '/mcp' ? 'POST' : 'GET', headers: { authorization: 'Bearer example' },
  }));
  await send('/.well-known/oauth-protected-resource');
  assert.equal(relay.accepted.size, 0);
  await send('/mcp');
  assert.equal(relay.accepted.size, 1);
  status = 401;
  await send('/mcp');
  assert.equal(relay.accepted.size, 0);
});

test('relay counts refused token requests as failed sign-ins, but not other errors', async () => {
  const statuses = [];
  const { relay, ws } = fixture(msg => {
    const { id, path } = JSON.parse(msg);
    const status = statuses.shift();
    relay.webSocketMessage(ws, JSON.stringify({ id, status, body: path }));
  });
  const send = (path, status) => {
    statuses.push(status);
    return relay.fetch(new Request(`https://relay.test${path}`, {
      method: 'POST', body: 'grant_type=refresh_token', headers: { 'cf-connecting-ip': '192.0.2.9', authorization: 'Bearer example' },
    }));
  };
  for (let i = 0; i < 25; i++) assert.equal((await send('/mcp', 500)).status, 500, 'an app error is not a failed sign-in');
  for (let i = 0; i < 25; i++) assert.equal((await send('/authorize', 400)).status, 400, 'a malformed authorize is not');
  assert.equal(relay.failures.size, 0);
  for (let i = 0; i < 20; i++) assert.equal((await send('/token', 400)).status, 400);
  assert.equal((await send('/token', 200)).status, 429);
});

test('strangers can neither stop accepted calls nor send the app a body', async () => {
  const sent = [];
  let hold = false;
  const { relay, ws } = fixture(msg => {
    const m = JSON.parse(msg);
    sent.push(m);
    const auth = m.headers.find(([k]) => k === 'authorization')?.[1];
    if (!hold) queueMicrotask(() => relay.webSocketMessage(ws, JSON.stringify({ id: m.id, status: auth === 'Bearer good' ? 200 : 401, body: m.body })));
  });
  relay.formDeadline = 50;
  const call = (path, ip, auth, body) => relay.fetch(new Request(`https://relay.test${path}`, {
    method: 'POST', body, duplex: 'half', headers: { 'cf-connecting-ip': ip, ...(auth ? { authorization: auth } : {}) },
  }));
  const forever = () => new ReadableStream();
  // No credential: answered here, as the app would, and counted.
  const none = await call('/mcp', '203.0.113.1', null, forever());
  assert.equal(none.status, 401);
  assert.equal(none.headers.get('www-authenticate'), 'Bearer resource_metadata="https://relay.test/.well-known/oauth-protected-resource/mcp"');
  assert.equal(relay.failures.get('203.0.113.1').count, 1);
  assert.equal(sent.length, 0);
  // An unknown credential: the app says no without ever seeing the body.
  assert.equal((await call('/mcp', '203.0.113.2', 'Bearer guess', '\u0001'.repeat(1 << 20))).status, 401);
  assert.deepEqual(sent.map(m => m.body), ['']);
  // One the app accepts gets its body through, and is not asked about again.
  assert.equal(await (await call('/mcp', '198.51.100.1', 'Bearer good', 'one')).text(), 'one');
  assert.equal(await (await call('/mcp', '198.51.100.1', 'Bearer good', 'two')).text(), 'two');
  assert.deepEqual(sent.map(m => m.body), ['', '', 'one', 'two']);

  // Strangers fill everything they can reach: bodies that never end, and questions the app holds.
  const stalled = ['203.0.113.3', '203.0.113.3', '203.0.113.3', '203.0.113.4', '203.0.113.4', '203.0.113.5'].map(ip => call('/token', ip, null, forever()));
  hold = true;
  const guesses = Array.from({ length: 6 }, (_, i) => call('/mcp', `203.0.113.${10 + i}`, `Bearer guess${i}`, forever()));
  await new Promise(resolve => setTimeout(resolve, 5));
  hold = false;
  const real = await Promise.all(Array.from({ length: 8 }, () => call('/mcp', '198.51.100.1', 'Bearer good', 'work')));
  assert.deepEqual(real.map(r => r.status), Array(8).fill(200), 'every accepted call still goes through');
  assert.deepEqual((await Promise.all(stalled)).map(r => r.status), [408, 408, 503, 408, 408, 503], 'two bodies per address, four in all');
  assert.equal(relay.failures.get('203.0.113.3').count, 2, 'a body that never ends is a failed try');
  relay.bridge = 5;
  relay.drop(ws);
  assert.deepEqual((await Promise.all(guesses)).map(r => r.status).sort(), [502, 502, 502, 502, 503, 503]);
  assert.equal(relay.waiting.size, 0);
  assert.equal((await call('/token', '203.0.113.9', null, 'a'.repeat(16 * 1024 + 1))).status, 413);
});

test('an accepted credential outlasts the relay going to sleep, a refused one does not', async () => {
  const sent = [];
  let status = 200, attachment = { conn: 'one' };
  const make = () => {
    const ws = { readyState: WebSocket.OPEN, deserializeAttachment: () => attachment, serializeAttachment: a => { attachment = structuredClone(a); },
      send: msg => { sent.push(JSON.parse(msg).body); relay.webSocketMessage(ws, JSON.stringify({ id: JSON.parse(msg).id, status })); } };
    const relay = new Relay({ getWebSockets: () => [ws], setWebSocketAutoResponse() {} }, {});
    return relay;
  };
  const call = (relay, body) => relay.fetch(new Request('https://relay.test/mcp', { method: 'POST', body, headers: { authorization: 'Bearer good' } }));
  // Calls that arrive together ask once.
  const first = make();
  assert.deepEqual((await Promise.all([call(first, 'a'), call(first, 'b')])).map(r => r.status), [200, 200]);
  assert.deepEqual(sent.splice(0), ['', 'a', 'b']);
  assert.ok(!JSON.stringify(attachment).includes('good'), 'only hashes are kept');
  // A new object after the old one slept.
  const woken = make();
  assert.equal((await call(woken, 'c')).status, 200);
  assert.deepEqual(sent.splice(0), ['c']);
  status = 401;
  assert.equal((await call(woken, 'd')).status, 401);
  assert.deepEqual(attachment.accepted, []);
  sent.length = 0;
  assert.equal((await call(make(), 'e')).status, 401);
  assert.deepEqual(sent, [''], 'asked again, without the body');
});

/** A relay whose app connects, breaks off and comes back. `Response` with status 101 exists only at Cloudflare. */
async function connections() {
  let sockets = [];
  globalThis.WebSocketPair = function () {
    const sent = [];
    let attachment = null;
    const server = { sent, readyState: WebSocket.OPEN, send: m => sent.push(JSON.parse(m)), serializeAttachment: a => { attachment = a; },
      deserializeAttachment: () => attachment, close() { this.readyState = WebSocket.CLOSED; } };
    return { 0: {}, 1: server };
  };
  const relay = new Relay({ getWebSockets: () => [...sockets], acceptWebSocket(ws) { sockets.push(ws); }, setWebSocketAutoResponse() {} }, { SECRET: 's', RELAY_VERSION: '7' });
  globalThis.crypto.subtle.timingSafeEqual ??= (a, b) => Buffer.compare(a, b) === 0;
  await accepted(relay, 'Bearer good');
  const connect = async () => {
    // Node's Response refuses 101: everything before it has happened then.
    const refused = await relay.fetch(new Request('https://relay.test/connect', { headers: { upgrade: 'websocket', authorization: 'Bearer s' } })).catch(e => { assert.ok(e instanceof RangeError, String(e)); });
    assert.equal(refused, undefined, String(refused?.status));
    return sockets.at(-1);
  };
  const breaks = ws => { ws.readyState = WebSocket.CLOSED; sockets = sockets.filter(w => w !== ws); relay.webSocketClose(ws); };
  const call = body => relay.fetch(new Request('https://relay.test/mcp', { method: 'POST', body, headers: { authorization: 'Bearer good' } }));
  const settle = async (done = () => true) => { for (let i = 0; i < 200; i++) { await new Promise(resolve => setTimeout(resolve, 5)); if (done()) return; } };
  const give = (ws, id, body) => relay.webSocketMessage(ws, JSON.stringify({ id, status: 200, body }));
  return { relay, connect, breaks, call, settle, give };
}

test('a call outlives a short break: its answer comes over the next connection, and nothing is sent twice', async () => {
  const { relay, connect, breaks, call, settle, give } = await connections();
  const first = await connect();
  const open = call('build');
  await settle(() => first.sent.length === 1);
  const { id } = first.sent[0];
  breaks(first);
  // One that comes in the break waits for the connection.
  const late = call('test');
  await settle(() => relay.returned.size === 1);
  const second = await connect();
  await settle(() => second.sent.length === 1);
  assert.deepEqual(second.sent.map(m => m.body), ['test'], 'the call the app has is not sent again');
  give(first, id, 'from the old connection');
  give(second, id, 'built');
  give(second, second.sent[0].id, 'tested');
  assert.deepEqual([await (await open).text(), await (await late).text()], ['built', 'tested']);
  assert.equal(relay.waiting.size, 0);
  // A new connection beside one that still looks alive does the same.
  const kept = call('lint');
  await settle(() => second.sent.length === 2);
  const third = await connect();
  relay.webSocketClose(second);
  give(third, second.sent.at(-1).id, 'linted');
  assert.equal(await (await kept).text(), 'linted');
});

test('a call ends when the app stays away, and at once when it said goodbye', async () => {
  const { relay, connect, breaks, call, settle } = await connections();
  relay.bridge = 30; relay.arrival = 20;
  const first = await connect();
  const open = call('build');
  await settle(() => first.sent.length === 1);
  breaks(first);
  const late = call('test');
  assert.deepEqual([(await open).status, (await late).status], [502, 503]);
  relay.bridge = relay.arrival = 60000;
  const second = await connect();
  const last = call('build');
  await settle(() => second.sent.length === 1);
  relay.webSocketMessage(second, 'bye');
  breaks(second);
  assert.deepEqual([(await last).status, (await call('test')).status], [502, 503]);
  assert.equal(relay.waiting.size, 0);
});
