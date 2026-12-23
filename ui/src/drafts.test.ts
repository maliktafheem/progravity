import { describe, expect, it } from 'vitest';
import { draftKey, MAX_DRAFTS, putDraft, putKept, type Drafts, type Kept } from './drafts';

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

  it('keeps other unfinished input until it is empty, the newest when full', () => {
    let k: Kept = putKept({}, 'commit:p1', 'Fix the parser', 1);
    expect(k['commit:p1'].value).toBe('Fix the parser');
    k = putKept(k, 'commit:p1', '', 2);
    expect(k).toEqual({});
    for (let i = 0; i < MAX_DRAFTS + 1; i++) k = putKept(k, `k${i}`, { i }, 10 + i);
    expect(Object.keys(k)).toHaveLength(MAX_DRAFTS);
    expect(k.k0).toBeUndefined();
  });
});
