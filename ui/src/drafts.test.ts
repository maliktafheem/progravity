import { describe, expect, it } from 'vitest';
import { draftKey, MAX_DRAFTS, putDraft, type Drafts } from './drafts';

describe('drafts', () => {
  it('keys a chat by its id and a new chat by its project', () => {
    expect(draftKey('c1', 'p1')).toBe('c1');
    expect(draftKey(null, 'p1')).toBe('new:p1');
    expect(draftKey(null, null)).toBe('new:');
  });

  it('saves text, removes a blank draft and keeps the newest when full', () => {
    let d: Drafts = putDraft({}, 'a', 'hello', 1);
    expect(d.a.text).toBe('hello');
    d = putDraft(d, 'a', '   ', 2);
    expect(d.a).toBeUndefined();
    for (let i = 0; i < MAX_DRAFTS + 3; i++) d = putDraft(d, `k${i}`, `t${i}`, 10 + i);
    expect(Object.keys(d)).toHaveLength(MAX_DRAFTS);
    expect(d.k0).toBeUndefined();
    expect(d[`k${MAX_DRAFTS + 2}`].text).toBe(`t${MAX_DRAFTS + 2}`);
  });
});
