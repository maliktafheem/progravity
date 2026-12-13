// node scripts/capture-batch.mjs <out.json> <stopFile> [all] (debug app with DevTools port 9333): record the real Gemini page's
// batchexecute calls (RPC id, decoded f.req payload, response body) over DevTools until <stopFile> exists. With `all`, also
// every other fetch/XHR to a Google host (method, scrubbed URL and response size only; no request body, which can hold the anti-bot token).
// Never writes a credential: the `at` token and every query value outside an allowlist are dropped, and request headers
// are not recorded. Responses can carry location and account links: they are scrubbed (capture-guard.mjs), and the file
// is written only when the leak scan is clean (no token, email, path, user name or location left).
import fs from 'node:fs';
import { scrubFrames, writeChecked } from './capture-guard.mjs';
const [out, stopFile, all] = process.argv.slice(2);
const list = await (await fetch('http://127.0.0.1:9333/json/list')).json();
const t = list.find(t => t.type === 'page' && t.url.startsWith('https://gemini.google.com/') && !t.url.includes('__progravity'));
if (!t) { console.log('no real Gemini page'); process.exit(1); }
const ws = new WebSocket(t.webSocketDebuggerUrl);
let n = 0; const pend = new Map();
const send = (method, params = {}) => new Promise(res => { const id = ++n; pend.set(id, res); ws.send(JSON.stringify({ id, method, params })); });
const SAFE_Q = new Set(['rpcids', 'source-path', 'hl', 'rt', 'query_signature', 'variables']); // query_signature: a constant in Gemini's public scripts (checked 2026-12-06)
const SAFE_H = new Set(['accept', 'content-type']);
const scrubUrl = u => { const i = u.indexOf('?'); if (i < 0) return u;
  return u.slice(0, i + 1) + u.slice(i + 1).split('&').filter(p => SAFE_Q.has(decodeURIComponent(p.split('=')[0]))).join('&'); };
const freq = data => { const p = new URLSearchParams(data || ''); const f = p.get('f.req'); try { return JSON.parse(f); } catch { return f; } };
const calls = new Map(); const done = [];
ws.onmessage = async m => {
  const d = JSON.parse(m.data);
  if (d.id && pend.has(d.id)) { pend.get(d.id)(d.result ?? d); pend.delete(d.id); return; }
  if (d.method === 'Network.requestWillBeSent') {
    const r = d.params.request, batch = r.url.includes('/batchexecute');
    const other = all && ['XHR', 'Fetch'].includes(d.params.type) && /^https:\/\/[^/]*(google\.com|googleapis\.com)\//.test(r.url);
    if (batch || other) calls.set(d.params.requestId, { at: new Date().toISOString(), method: r.method, url: scrubUrl(r.url),
      headers: Object.fromEntries(Object.entries(r.headers || {}).map(([k, v]) => [k, SAFE_H.has(k.toLowerCase()) ? v : '<present>'])),
      ...(batch ? { freq: freq(r.postData) } : { bodyLength: (r.postData || '').length }) });
  }
  if (d.method === 'Network.responseReceived' && calls.has(d.params.requestId)) calls.get(d.params.requestId).status = d.params.response.status;
  if (d.method === 'Network.loadingFinished' && calls.has(d.params.requestId)) {
    const c = calls.get(d.params.requestId); calls.delete(d.params.requestId);
    const b = await send('Network.getResponseBody', { requestId: d.params.requestId });
    c.response = !('freq' in c) ? `<${(b.body || '').length} chars>` : b.base64Encoded ? '<binary>' : scrubFrames(b.body || ''); done.push(c);
    console.log(c.at, c.url.replace(/.*rpcids=([^&]*).*/, '$1'), c.status);
  }
};
await new Promise(r => ws.onopen = r);
await send('Network.enable', { maxTotalBufferSize: 50e6 });
while (!fs.existsSync(stopFile)) await new Promise(r => setTimeout(r, 300));
await new Promise(r => setTimeout(r, 1500));
const { hits, written } = writeChecked(out, JSON.stringify(done, null, 1));
console.log(`${done.length} calls`, 'leak scan:', JSON.stringify(hits), written ? 'written' : 'NOT WRITTEN');
ws.close();
process.exit(written ? 0 : 1);
