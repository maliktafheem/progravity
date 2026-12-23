// node scripts/capture-uplinks.mjs <out.json> <stopFile> (debug app with DevTools port 9333): record the real Gemini page's uplinks and uploads over DevTools until <stopFile> exists.
// Keeps only what the protocol study needs and never writes a credential: query values outside an allowlist, header values
// outside an allowlist, the anti-bot token and API keys are replaced; downlinks (they carry location) are skipped.
// The file is written only when the leak scan is clean (capture-guard.mjs).
import fs from 'node:fs';
import { writeChecked } from './capture-guard.mjs';
const [out, stopFile] = process.argv.slice(2);
const list = await (await fetch('http://127.0.0.1:9333/json/list')).json();
const t = list.find(t => t.type === 'page' && t.url.startsWith('https://gemini.google.com/app'));
const ws = new WebSocket(t.webSocketDebuggerUrl);
let n = 0; const pend = new Map();
const send = (method, params = {}) => new Promise(res => { const id = ++n; pend.set(id, res); ws.send(JSON.stringify({ id, method, params })); });
const reqs = new Map();
const interesting = u => u.startsWith('https://geminiweb-pa.clients6.google.com/v1/processSession') || u.startsWith('https://content-push.googleapis.com/')
  || u.startsWith('https://push.clients6.google.com/') || u.includes('/upload') && u.includes('google');
const SAFE_Q = new Set(['VER', 'RID', 'CVER', 'TYPE', 'CI', 'AID', 't', 'rpcids', 'source-path', 'hl', 'rt', 'upload_protocol', 'zx']);
const SAFE_H = new Set(['content-type', 'x-goog-upload-protocol', 'x-goog-upload-command', 'x-goog-upload-header-content-length', 'x-goog-upload-header-content-type',
  'x-goog-upload-offset', 'x-goog-upload-status', 'x-goog-upload-chunk-granularity', 'x-goog-upload-size-received', 'content-length', 'x-goog-upload-file-name']);
const scrubUrl = u => { const i = u.indexOf('?'); if (i < 0) return u;
  return u.slice(0, i + 1) + u.slice(i + 1).split('&').map(p => { const k = decodeURIComponent(p.split('=')[0]); return SAFE_Q.has(k) ? p : `${p.split('=')[0]}=<redacted>`; }).join('&'); };
const headers = h => Object.fromEntries(Object.entries(h || {}).map(([k, v]) => [k, SAFE_H.has(k.toLowerCase()) ? v
  : /^x-goog-upload-(url|control-url)$/i.test(k) ? scrubUrl(v) : '<present>']));
const varint = (b, i) => { let v = 0, s = 0, c; do { c = b[i++]; v += (c & 0x7f) * 2 ** s; s += 7; } while (c & 0x80); return [v, i]; };
const printable = b => b.length > 0 && [...b].every(c => c >= 32 && c < 127 || c === 10 || c >= 128);
const show = s => s.startsWith('!') ? `<anti-bot token removed, ${s.length} chars>` : /AIza[0-9A-Za-z_-]{20,}/.test(s) ? '<api key removed>'
  : JSON.stringify(s.slice(0, 240)) + (s.length > 240 ? `…(${s.length})` : '');
function walk(b, path, depth) {
  let i = 0; const res = [];
  try {
    while (i < b.length) {
      let key; [key, i] = varint(b, i); const f = key >> 3, ty = key & 7; if (f === 0) throw 0;
      if (ty === 0) { let v; [v, i] = varint(b, i); res.push(`${path}.${f} int ${v}`); }
      else if (ty === 2) { let len; [len, i] = varint(b, i); const sub = b.subarray(i, i + len); i += len; if (i > b.length) throw 0;
        const kids = depth < 14 && !printable(sub) ? walk(sub, `${path}.${f}`, depth + 1) : null;
        if (kids) res.push(...kids); else res.push(`${path}.${f} ${printable(sub) ? show(sub.toString('utf8')) : `bytes(${len})`}`); }
      else if (ty === 5) { i += 4; res.push(`${path}.${f} fixed32`); } else if (ty === 1) { i += 8; res.push(`${path}.${f} fixed64`); } else throw 0;
    }
    return res;
  } catch { return null; }
}
const body = (url, data) => {
  if (!data) return null;
  if (url.includes('processSession')) {
    return data.split('&').map(p => { const [k, v = ''] = p.split('=');
      if (!k.startsWith('req')) return { [k]: ['count', 'ofs'].includes(k) ? v : '<redacted>' };
      const raw = decodeURIComponent(v.replace(/\+/g, ' '));
      const b = Buffer.from(raw, 'base64');
      return { [k]: walk(b, '', 0) || `undecoded(${b.length} bytes)` }; });
  }
  return data.length < 4096 && /^[\x09\x0a\x0d\x20-\x7e]*$/.test(data) ? data : `<${data.length} bytes>`;
};
ws.onmessage = async m => {
  const d = JSON.parse(m.data);
  if (d.id) { pend.get(d.id)?.(d.result); return; }
  const p = d.params;
  if (d.method === 'Network.requestWillBeSent' && interesting(p.request.url) && p.request.method !== 'GET') {
    let data = p.request.postData;
    if (!data && p.request.hasPostData) data = (await send('Network.getRequestPostData', { requestId: p.requestId }))?.postData;
    reqs.set(p.requestId, { at: new Date(p.timestamp * 1000 || Date.now()).toISOString?.() ?? '', method: p.request.method,
      url: scrubUrl(p.request.url), headers: headers(p.request.headers), body: body(p.request.url, data) });
  }
  if (d.method === 'Network.responseReceived' && reqs.has(p.requestId)) {
    Object.assign(reqs.get(p.requestId), { status: p.response.status, responseHeaders: headers(p.response.headers) });
  }
  if (d.method === 'Network.loadingFinished' && reqs.has(p.requestId)) {
    const r = reqs.get(p.requestId);
    if (!r.url.includes('processSession')) {
      const b = await send('Network.getResponseBody', { requestId: p.requestId });
      r.responseBody = b ? (b.base64Encoded ? `<${b.body.length} base64 chars>` : body('', b.body)) : null;
    }
  }
};
await new Promise(r => ws.onopen = r);
await send('Network.enable', { maxPostDataSize: 1 << 20 });
console.log('recording', t.url.slice(0, 40));
while (!fs.existsSync(stopFile)) await new Promise(r => setTimeout(r, 300));
await new Promise(r => setTimeout(r, 1500));
const text = JSON.stringify([...reqs.values()], null, 1);
const { hits, written } = writeChecked(out, text);
console.log('records', reqs.size, 'leak scan:', JSON.stringify(hits), written ? 'written' : 'NOT WRITTEN');
process.exit(written ? 0 : 1);
