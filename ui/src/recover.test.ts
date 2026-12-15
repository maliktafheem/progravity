import { describe, expect, it } from 'vitest';
import { editedFiles, undoSummary } from './Recover';
import { receiptLines } from './logic';
import type { Message } from './tauri';

describe('undo', () => {
  it('lists the files a reply itself edited, once each, in first-touch order', () => {
    const m: Message = { role: 'gemini', tools: [
      { name: 'edit_file', ok: true, args: { path: 'src/a.ts' } },
      { name: 'read_file', ok: true, args: { path: 'src/b.ts' } },
      { name: 'write_file', ok: false, args: { path: 'src/denied.ts' } },
      { name: 'write_file', ok: true, args: { path: 'src/c.ts' } },
      { name: 'edit_file', ok: true, args: { path: 'src/a.ts' } },
    ] };
    expect(editedFiles(m)).toEqual(['src/a.ts', 'src/c.ts']);
    const image: Message = { role: 'gemini', tools: [{ name: 'generate_image', ok: true, args: { prompt: 'x', path: 'a.png' }, saved: 'a.jpg' }] };
    expect(editedFiles(image)).toEqual(['a.jpg']);
  });
  it('sums up what the undo did', () => {
    expect(undoSummary([{ path: 'a', status: 'restored' }, { path: 'b', status: 'conflict' }, { path: 'c', status: 'unchanged' }])).toBe('Undo: 1 restored, 1 kept.');
    expect(undoSummary([{ path: 'a', status: 'unchanged' }])).toBe('Every file was already as it was before this reply.');
    expect(undoSummary([{ path: 'a', status: 'error', error: 'denied' }])).toBe('Undo: 1 failed.');
    // A file the reply created is deleted, with a copy kept.
    expect(undoSummary([{ path: 'a', status: 'restored' }, { path: 'n', status: 'removed', kept: 'k1' }])).toBe('Undo: 1 restored, 1 deleted.');
    // ...and Put back brings it back as the reply made it.
    expect(undoSummary([{ path: 'a', status: 'restored' }, { path: 'n', status: 'returned' }])).toBe('Undo: 1 restored, 1 put back.');
  });
});

describe('receipt', () => {
  const attempt = { at_ms: 0, mode: 'ask' as const, model: { mode: '4 Neon', level: 'High' }, connector: 'verified' as const,
    prompt_sha256: 'p', attachment_sha256: [], conversation_path: null, evidence: 'reply' as const, tools_before: 0 };
  it('says how delivery ended, when, on which model, and whether the tools were attached', () => {
    expect(receiptLines({ mode: 'ask', input_sha256: 'i', delivery: 'delivered', attempts: [attempt] }, () => '19:35:51'))
      .toEqual(['Delivered', 'Sent at 19:35:51', 'Gemini showed 4 Neon High', 'Project tools attached and checked']);
  });
  it('names a retry and an unseen model', () => {
    const second = { ...attempt, model: null, connector: 'unchecked' as const };
    expect(receiptLines({ mode: 'ask', input_sha256: 'i', delivery: 'uncertain', attempts: [attempt, second] }, () => 't'))
      .toEqual(['Delivery uncertain', 'Sent at t (attempt 2)', 'The model Gemini used was not seen']);
  });
});
