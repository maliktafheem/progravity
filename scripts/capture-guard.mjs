// Shared by the debug capture scripts (capture-batch, capture-uplinks, scrub-frames): removes the account's
// approximate location block and account links from Gemini responses, and writes a capture only when a leak
// scan finds nothing. A file with a hit is never written (repo review 2026-12-12): the scan prints counts only.
import fs from 'node:fs';
import os from 'node:os';

// Quotes may be escaped once or more (batchexecute answers nest JSON in strings), so Q matches `"`, `\"`, `\\\"`.
const Q = String.raw`\\*"`;
export const scrubFrames = t => t
  .replace(new RegExp(String.raw`\[${Q}(?:(?!${Q}).)*${Q},${Q}SWML_DESCRIPTION_FROM_YOUR_INTERNET_ADDRESS${Q},0,null,${Q}(?:(?!${Q}).)*${Q}\]`, 'g'),
    '["<location removed>","SWML_DESCRIPTION_FROM_YOUR_INTERNET_ADDRESS",0,null,"<removed>"]')
  .replace(/maps\/vt\/data=[A-Za-z0-9_\-]+/g, 'maps/vt/data=<removed>')
  // Links to things in the account (generated images, uploads, downloads) and their signed `$A…` values.
  .replace(/\/(rd-)?gg(-dl)?\/[A-Za-z0-9_\-=]+/g, '/$1gg$2/<id>')
  .replace(/\/contrib_service\/[A-Za-z0-9_\/\-]+/g, '/contrib_service/<id>')
  .replace(/download\?c(=|\\*u003d)[A-Za-z0-9_\-%=&.]+/g, 'download?c=<removed>')
  .replace(/\$A[A-Za-z0-9+\/=_\-]{8,}/g, '$<removed>');

const escape = s => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/** Counts of each kind of leak left in `text` (never the matches). */
export function leakHits(text, user = os.userInfo().username) {
  const checks = {
    sapisid: /SAPISID/gi, apiKey: /AIza[0-9A-Za-z_\-]{20,}/g, secureCookie: /__Secure-/g, authorization: /authorization|SAPISIDHASH|Bearer /gi,
    oauth: /ya29\.|oauth/gi, email: /[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[a-z]{2,}/gi, sessionOrWiz: /gsessionid(?!=<redacted>)|SNlM0e|FdrFJe/gi,
    localPath: /[A-Za-z]:\\\\|\\\\Users\\\\|\/Users\//g,
    location: /maps\/vt\/data=(?!<removed>)|(?<!<location removed>",")SWML_DESCRIPTION_FROM_YOUR_INTERNET_ADDRESS/gi, botguard: /"![A-Za-z0-9_\-]{30,}/g,
    accountLink: /\/(rd-)?gg(-dl)?\/(?!<id>)|\/contrib_service\/(?!<id>)|download\?c(?!=<removed>)|\$A[A-Za-z0-9+\/=_\-]{8,}/g,
  };
  if (user && user.length >= 3) checks.userName = new RegExp(escape(user), 'gi');
  return Object.fromEntries(Object.entries(checks).map(([k, re]) => [k, (text.match(re) || []).length]));
}

/** Write `text` to `out` only when the leak scan is clean. Returns the scan; `written` says whether it was saved. */
export function writeChecked(out, text, user) {
  const hits = leakHits(text, user);
  const clean = Object.values(hits).every(n => n === 0);
  if (clean) fs.writeFileSync(out, text);
  else fs.rmSync(out, { force: true });
  return { hits, written: clean };
}
