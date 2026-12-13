import { createHash } from 'node:crypto';
import { createReadStream, createWriteStream } from 'node:fs';
import { mkdtemp, readFile, rename, rm, stat } from 'node:fs/promises';
import { join } from 'node:path';
import { Readable } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { fileURLToPath } from 'node:url';

const assets = fileURLToPath(new URL('../src-tauri/assets/', import.meta.url));
const { version, sha256 } = JSON.parse(await readFile(join(assets, 'cloudflared.json'), 'utf8'));
const binary = join(assets, 'cloudflared.exe');
const release = `https://github.com/cloudflare/cloudflared/releases/download/${version}`;

async function verify(file) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(file)) hash.update(chunk);
  if (hash.digest('hex') !== sha256) {
    throw new Error('cloudflared SHA-256 mismatch. Remove any invalid assets/cloudflared.exe and retry.');
  }
}

const existing = await stat(binary).catch(error => {
  if (error.code !== 'ENOENT') throw error;
});
if (existing) {
  await verify(binary);
} else {
  const temp = await mkdtemp(join(assets, '.cloudflared-'));
  const download = join(temp, 'cloudflared.exe');
  try {
    const response = await fetch(`${release}/cloudflared-windows-amd64.exe`, {
      signal: AbortSignal.timeout(180_000),
    });
    if (!response.ok) throw new Error(`GitHub release download returned HTTP ${response.status}`);
    await pipeline(Readable.fromWeb(response.body), createWriteStream(download, { flags: 'wx' }));
    await verify(download);
    await rename(download, binary);
  } finally {
    await rm(temp, { recursive: true });
  }
}
console.log(`Verified cloudflared ${version} (Windows x64)`);
