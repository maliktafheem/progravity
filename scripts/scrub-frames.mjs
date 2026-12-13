// node scripts/scrub-frames.mjs <in> <out>
// Cleans Gemini processSession frames before they are shared (e.g. with agent2): removes the account's
// approximate location block, then scans for leaks and prints counts only (never the matches).
// Input: raw downlink text, or a hollow_chat_turn/hollow_turn result JSON (capturedHops[].rawFrames).
// <out> is written only when the scan is clean (capture-guard.mjs).
import fs from 'node:fs';
import { scrubFrames, writeChecked } from './capture-guard.mjs';

const [inp, out] = process.argv.slice(2);
const raw = fs.readFileSync(inp, 'utf8').replace(/^﻿/, '');
let text = scrubFrames(raw);
try {
  // Frames inside a JSON result are escaped strings, so they are cleaned one by one.
  const r = JSON.parse(raw);
  if (Array.isArray(r?.capturedHops)) {
    for (const hop of r.capturedHops) hop.rawFrames = (hop.rawFrames || []).map(scrubFrames);
    text = JSON.stringify(r, null, 1);
  }
} catch { /* plain frames: already cleaned */ }

const { hits, written } = writeChecked(out, text);
console.log('locations removed:', (text.match(/<location removed>/g) || []).length, 'leak scan:', JSON.stringify(hits));
if (!written) { console.error('LEAK SCAN FAILED: nothing was written'); process.exit(1); }
