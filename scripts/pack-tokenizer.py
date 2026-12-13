# Packs Gemma 4's tokenizer into src-tauri/assets/gemma4.tok, the compact file the app counts tokens
# with (src-tauri/src/tokens.rs; why: docs/research/token-counting.md). Run once per tokenizer update:
#   python scripts/pack-tokenizer.py <tokenizer.json>
# Source: https://huggingface.co/google/gemma-4-E4B-it/resolve/main/tokenizer.json (Apache 2.0).
#
# Layout, little endian:
#   b"GTK1", u32 vocabulary size, u32 merge count, u32 special-token count;
#   the special tokens' ids, u32 each (Gemma matches them whole, before anything else);
#   the vocabulary in id order: u8 length (255 means a u16 length follows), then the UTF-8 bytes;
#   the merges in rank order: the two token ids, 18 bits each, packed little endian (9 bytes per 2 merges).
import hashlib, json, os, struct, sys

SHA256 = '91d9cf86906f78e197021fda88214d448e5c120665d0243a8e776e046986c6bc'
raw = open(sys.argv[1], 'rb').read()
if hashlib.sha256(raw).hexdigest() != SHA256:
    sys.exit('tokenizer.json differs from the one measured on 2026-12-04; check the counts before updating SHA256')
t = json.loads(raw)
m = t['model']
assert m['type'] == 'BPE' and m['byte_fallback'] and not m['ignore_merges'] and m['continuing_subword_prefix'] is None
assert t['normalizer'] == {'type': 'Replace', 'pattern': {'String': ' '}, 'content': '▁'}
vocab = m['vocab']
n = len(vocab)
assert sorted(vocab.values()) == list(range(n)) and n <= 1 << 18
by_id = [''] * n
for s, i in vocab.items():
    by_id[i] = s
special = [a['id'] for a in t['added_tokens']]
assert all(by_id[i] == a['content'] and not a['normalized'] and not a['lstrip'] and not a['rstrip'] and not a['single_word']
           for i, a in zip(special, t['added_tokens']))
pairs = [tuple(x if isinstance(x, list) else x.split(' ')) for x in m['merges']]
assert len(set(pairs)) == len(pairs), 'a repeated merge would make first-wins and last-wins differ'
assert all(a + b in vocab for a, b in pairs)

out = bytearray(b'GTK1') + struct.pack('<III', n, len(pairs), len(special))
out += b''.join(struct.pack('<I', i) for i in special)
for s in by_id:
    b = s.encode('utf-8')
    out += (bytes([len(b)]) if len(b) < 255 else bytes([255]) + struct.pack('<H', len(b))) + b
acc = bits = 0
for a, b in pairs:
    for v in (vocab[a], vocab[b]):
        acc |= v << bits
        bits += 18
        while bits >= 8:
            out.append(acc & 255)
            acc >>= 8
            bits -= 8
if bits:
    out.append(acc & 255)
dest = os.path.join(os.path.dirname(__file__), '..', 'src-tauri', 'assets', 'gemma4.tok')
open(dest, 'wb').write(out)
print(f'{os.path.normpath(dest)}: {len(out):,} bytes, {n:,} tokens, {len(pairs):,} merges, {len(special)} special tokens')
