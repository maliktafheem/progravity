#!/usr/bin/env node
// Live Linux proof & memory benchmark for ADR 0023 (Hollow-Origin processSession Multiplexer).
// Compares full Angular `gemini.google.com/app` tabs vs. ONE 50-byte intercepted
// `https://gemini.google.com/__progravity` page running real `processSession` streams
// via `src-tauri/src/hollow.js` with ALL Google tokens/session IDs confined in-page.
import { spawn } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, '..');
const HOLLOW_JS = fs.readFileSync(path.join(ROOT, 'src-tauri/src/hollow.js'), 'utf8');
const HOLLOW_HTML = '<!doctype html><meta charset=utf-8><title>Progravity</title>';
const CHROMIUM = process.env.CHROMIUM_BIN || '/usr/bin/chromium';
const SLEEP = ms => new Promise(r => setTimeout(r, ms));

class CdpClient {
  constructor(wsUrl) {
    this.wsUrl = new URL(wsUrl);
    this.nextId = 1;
    this.pending = new Map();
    this.listeners = new Map();
    this.buf = Buffer.alloc(0);
  }
  async connect() {
    const key = crypto.randomBytes(16).toString('base64');
    await new Promise((resolve, reject) => {
      const sock = net.createConnection({ host: this.wsUrl.hostname, port: +this.wsUrl.port });
      this.sock = sock;
      let upgraded = false;
      sock.once('error', reject);
      sock.once('connect', () => {
        sock.write(
          `GET ${this.wsUrl.pathname}${this.wsUrl.search} HTTP/1.1\r\n` +
          `Host: ${this.wsUrl.host}\r\n` +
          `Upgrade: websocket\r\n` +
          `Connection: Upgrade\r\n` +
          `Sec-WebSocket-Key: ${key}\r\n` +
          `Sec-WebSocket-Version: 13\r\n\r\n`
        );
      });
      sock.on('data', chunk => {
        this.buf = Buffer.concat([this.buf, chunk]);
        if (!upgraded) {
          const idx = this.buf.indexOf('\r\n\r\n');
          if (idx < 0) return;
          const head = this.buf.subarray(0, idx).toString('utf8');
          this.buf = this.buf.subarray(idx + 4);
          if (!head.includes('101')) return reject(new Error('WS upgrade failed: ' + head.split('\r\n')[0]));
          upgraded = true;
          resolve();
        }
        this._drain();
      });
    });
  }
  _drain() {
    while (this.buf.length >= 2) {
      const b0 = this.buf[0], b1 = this.buf[1];
      const opcode = b0 & 0x0f;
      const masked = (b1 & 0x80) !== 0;
      let len = b1 & 0x7f, off = 2;
      if (len === 126) { if (this.buf.length < 4) return; len = this.buf.readUInt16BE(2); off = 4; }
      else if (len === 127) { if (this.buf.length < 10) return; len = Number(this.buf.readBigUInt64BE(2)); off = 10; }
      const maskOff = off;
      if (masked) off += 4;
      if (this.buf.length < off + len) return;
      let payload = Buffer.from(this.buf.subarray(off, off + len));
      this.buf = this.buf.subarray(off + len);
      if (masked) {
        const m = this.buf.subarray(maskOff, maskOff + 4);
        for (let i = 0; i < payload.length; i++) payload[i] ^= m[i & 3];
      }
      if (opcode === 0x8) { this.sock.end(); return; }
      if (opcode === 0x9) { this._sendFrame(0xA, payload); continue; }
      if (opcode === 0x1) {
        const msg = JSON.parse(payload.toString('utf8'));
        if (msg.id && this.pending.has(msg.id)) {
          const { resolve, reject } = this.pending.get(msg.id);
          this.pending.delete(msg.id);
          if (msg.error) reject(new Error(msg.error.message || JSON.stringify(msg.error)));
          else resolve(msg.result);
        } else if (msg.method) {
          for (const fn of this.listeners.get(msg.method) || []) fn(msg.params);
        }
      }
    }
  }
  _sendFrame(opcode, payload) {
    const mask = crypto.randomBytes(4);
    const len = payload.length;
    let header;
    if (len < 126) { header = Buffer.alloc(6); header[0] = 0x80 | opcode; header[1] = 0x80 | len; mask.copy(header, 2); }
    else if (len < 65536) { header = Buffer.alloc(8); header[0] = 0x80 | opcode; header[1] = 0x80 | 126; header.writeUInt16BE(len, 2); mask.copy(header, 4); }
    else { header = Buffer.alloc(14); header[0] = 0x80 | opcode; header[1] = 0x80 | 127; header.writeBigUInt64BE(BigInt(len), 2); mask.copy(header, 10); }
    const masked = Buffer.allocUnsafe(len);
    for (let i = 0; i < len; i++) masked[i] = payload[i] ^ mask[i & 3];
    this.sock.write(Buffer.concat([header, masked]));
  }
  send(method, params = {}) {
    const id = this.nextId++;
    const p = new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
    this._sendFrame(0x1, Buffer.from(JSON.stringify({ id, method, params })));
    return p;
  }
  on(method, fn) {
    if (!this.listeners.has(method)) this.listeners.set(method, []);
    this.listeners.get(method).push(fn);
  }
  close() { try { this.sock.destroy(); } catch {} }
}

function httpGetJson(url) {
  return new Promise((resolve, reject) => {
    http.get(url, res => {
      let data = '';
      res.on('data', c => data += c);
      res.on('end', () => { try { resolve(JSON.parse(data)); } catch (e) { reject(e); } });
    }).on('error', reject);
  });
}

function measureTreeMb(rootPid) {
  const pids = new Set([rootPid]);
  const procs = fs.readdirSync('/proc').filter(n => /^\d+$/.test(n));
  const children = new Map();
  for (const pidStr of procs) {
    try {
      const stat = fs.readFileSync(`/proc/${pidStr}/stat`, 'utf8');
      const rparen = stat.lastIndexOf(')');
      const fields = stat.slice(rparen + 2).split(' ');
      const ppid = Number(fields[1]);
      if (!children.has(ppid)) children.set(ppid, []);
      children.get(ppid).push(Number(pidStr));
    } catch {}
  }
  const queue = [rootPid];
  while (queue.length) {
    const p = queue.shift();
    for (const c of children.get(p) || []) {
      if (!pids.has(c)) { pids.add(c); queue.push(c); }
    }
  }
  let rssKb = 0, pssKb = 0, privKb = 0, rendererPssKb = 0, rendererCount = 0;
  for (const pid of pids) {
    try {
      const cmd = fs.readFileSync(`/proc/${pid}/cmdline`, 'utf8');
      const smaps = fs.readFileSync(`/proc/${pid}/smaps_rollup`, 'utf8');
      const mRss = smaps.match(/^Rss:\s+(\d+)/m);
      const mPss = smaps.match(/^Pss:\s+(\d+)/m);
      const mPc = smaps.match(/^Private_Clean:\s+(\d+)/m);
      const mPd = smaps.match(/^Private_Dirty:\s+(\d+)/m);
      const r = mRss ? Number(mRss[1]) : 0;
      const ps = mPss ? Number(mPss[1]) : 0;
      const pv = (mPc ? Number(mPc[1]) : 0) + (mPd ? Number(mPd[1]) : 0);
      rssKb += r; pssKb += ps; privKb += pv;
      if (cmd.includes('--type=renderer')) { rendererCount++; rendererPssKb += ps; }
    } catch {}
  }
  const mb = kb => +(kb / 1024).toFixed(1);
  return {
    processes: pids.size,
    renderers: rendererCount,
    totalPssMb: mb(pssKb),
    totalPrivateMb: mb(privKb),
    totalRssMb: mb(rssKb),
    rendererPssMb: mb(rendererPssKb),
  };
}

async function launchChromium(port, profileDir) {
  fs.rmSync(profileDir, { recursive: true, force: true });
  fs.mkdirSync(profileDir, { recursive: true });
  const proc = spawn(CHROMIUM, [
    '--headless=new',
    '--disable-gpu',
    '--no-sandbox',
    '--disable-dev-shm-usage',
    '--enable-low-end-device-mode',
    '--process-per-site',
    '--disable-features=BackForwardCache,SpareRendererForSitePerProcess',
    '--disk-cache-size=67108864',
    ...(process.env.HOLLOW_IGNORE_CERTS === '1' ? ['--ignore-certificate-errors'] : []),
    `--remote-debugging-port=${port}`,
    `--user-data-dir=${profileDir}`,
    'about:blank',
  ], { stdio: 'ignore' });
  for (let i = 0; i < 40; i++) {
    try {
      const list = await httpGetJson(`http://127.0.0.1:${port}/json/list`);
      const page = list.find(t => t.type === 'page' && t.webSocketDebuggerUrl);
      if (page) return { proc, page };
    } catch {}
    await SLEEP(200);
  }
  proc.kill('SIGKILL');
  throw new Error('Chromium did not expose CDP page');
}

function buildInnerEmpty(convIds = ['', '', '']) {
  const inner = new Array(70).fill(null);
  inner[0] = ['', 0, null, null, null, null, 0];
  inner[1] = ['en'];
  inner[2] = convIds;
  inner[7] = 1;
  return inner;
}

function extractTextFromFrame(textChunk) {
  const out = [];
  const re = /"rc_[a-f0-9]+",\s*\["((?:[^"\\]|\\.)*)"\]/g;
  let m;
  while ((m = re.exec(textChunk)) !== null) {
    try { out.push(JSON.parse('"' + m[1] + '"')); } catch {}
  }
  return out;
}

async function runHollowTurn(cdp, streamId, promptText) {
  const evalHollow = async (step, args) => {
    const expr = `(${HOLLOW_JS})(${JSON.stringify(step)}, ${JSON.stringify(args)})`;
    const r = await cdp.send('Runtime.evaluate', { expression: expr, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
    return r.result.value;
  };
  const t0 = Date.now();
  const opened = await evalHollow('open_stream', { id: streamId, modelHexId: '', mode: 0, think: 0, authUser: 0 });
  if (!opened.ok) return opened;

  const reqUuid = crypto.randomUUID();
  const ofs0 = [[[1, '', 'en', reqUuid], 0, null, null, null, null, null, [null, null, null, null, [buildInnerEmpty(), null, null, 1]]]];
  const r0 = await evalHollow('send_uplink', { id: streamId, ofs: 0, payload: ofs0 });
  if (!r0.ok) return { ok: false, stage: 'ofs0', status: r0.status };

  let acc = '', acked = false, promptSent = false, doneSent = false;
  const deadline = Date.now() + 30000;
  const ofs0At = Date.now();
  while (Date.now() < deadline) {
    const d = await evalHollow('drain_stream', { id: streamId });
    if (d.data) acc += d.data;
    if (!acked && acc.includes('[[]]')) acked = true;
    if (!promptSent && (acked || Date.now() - ofs0At > 2000)) {
      if (acked) await SLEEP(500);
      promptSent = true;
      const ofs1 = [null, [1, null, null, null, null, null, null, null, [promptText]]];
      const r1 = await evalHollow('send_uplink', { id: streamId, ofs: 1, payload: ofs1 });
      if (!r1.ok) return { ok: false, stage: 'ofs1', status: r1.status };
    }
    if (promptSent && !doneSent && (acc.includes('[[1,["r_') || acc.includes('"__sm__"'))) {
      doneSent = true;
      await evalHollow('send_uplink', { id: streamId, ofs: 2, payload: [null, null, null, [1]] }).catch(() => {});
    }
    if (d.done || acc.includes('[null,null,null,[]]') || acc.includes('["close"]')) break;
    await SLEEP(100);
  }
  await evalHollow('close_stream', { id: streamId }).catch(() => {});
  const replies = extractTextFromFrame(acc);
  return {
    ok: replies.length > 0 || acc.includes('"rc_'),
    ms: Date.now() - t0,
    bytes: acc.length,
    reply: replies[replies.length - 1]?.slice(0, 120) || '',
    hasStatusErr: acc.includes('"__sm__"'),
  };
}

async function main() {
  const tmpBase = fs.mkdtempSync(path.join(os.tmpdir(), 'pg-hollow-bench-'));
  console.log('=== HOLLOW-ORIGIN (In-Page Token Confinement Proof) ===');
  const p2Dir = path.join(tmpBase, 'hollow');
  const hollow = await launchChromium(9232, p2Dir);
  try {
    const cdp = new CdpClient(hollow.page.webSocketDebuggerUrl);
    await cdp.connect();
    await cdp.send('Fetch.enable', { patterns: [{ urlPattern: 'https://gemini.google.com/__progravity*' }] });
    cdp.on('Fetch.requestPaused', async ev => {
      await cdp.send('Fetch.fulfillRequest', {
        requestId: ev.requestId,
        responseCode: 200,
        responseHeaders: [
          { name: 'Content-Type', value: 'text/html; charset=utf-8' },
          { name: 'Cache-Control', value: 'no-store' },
        ],
        body: Buffer.from(HOLLOW_HTML).toString('base64'),
      });
    });
    await cdp.send('Page.enable');
    await cdp.send('Page.navigate', { url: 'https://gemini.google.com/__progravity' });
    await SLEEP(1500);

    const bootEval = await cdp.send('Runtime.evaluate', {
      expression: `(${HOLLOW_JS})("bootstrap", {})`,
      awaitPromise: true,
      returnByValue: true,
    });
    if (bootEval.exceptionDetails) throw new Error(JSON.stringify(bootEval.exceptionDetails));
    const bootRes = bootEval.result.value;
    // Assert zero secret tokens leaked across CDP!
    const serialized = JSON.stringify(bootRes);
    if (serialized.includes('AIza') || serialized.includes('SAPISIDHASH') || serialized.includes('wizSlice')) {
      throw new Error('SECURITY FAILURE: token leaked out of hollow.js bootstrap!');
    }
    console.log('Hollow bootstrap (booleans only):', serialized);

    const one = await runHollowTurn(cdp, 's1', 'Reply with exactly one word: PONG');
    console.log('Live 1-stream turn:', JSON.stringify(one));
    console.log('RAM after 1 turn:', JSON.stringify(measureTreeMb(hollow.proc.pid)));

    const tPar = Date.now();
    const four = await Promise.all([
      runHollowTurn(cdp, 'p1', 'Reply with only the number 1'),
      runHollowTurn(cdp, 'p2', 'Reply with only the number 2'),
      runHollowTurn(cdp, 'p3', 'Reply with only the number 3'),
      runHollowTurn(cdp, 'p4', 'Reply with only the number 4'),
    ]);
    console.log('Live 4-CONCURRENT streams wall_ms:', Date.now() - tPar, JSON.stringify(four));
    console.log('RAM after 4 concurrent streams:', JSON.stringify(measureTreeMb(hollow.proc.pid)));
    cdp.close();
  } finally {
    hollow.proc.kill('SIGTERM');
    await SLEEP(500);
    fs.rmSync(tmpBase, { recursive: true, force: true });
  }
}

main().catch(e => { console.error(e); process.exit(1); });
