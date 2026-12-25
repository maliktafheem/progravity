import { describe, expect, it } from 'vitest';
import { appendOutput, atPrompt, commandRunning, encodeTerminalKey, mentionOutput, parseTerminalOutput, terminalReader, terminalReaderWithCursor, terminalText } from './terminal';

describe('terminal VT parser and key encoder', () => {
  it('parses SGR colors, bold, reset, and strips OSC titles', () => {
    const lines = parseTerminalOutput('\x1b]0;PowerShell\x07\x1b[1;32mPASS\x1b[0m \x1b[31mFAIL\x1b[0m\r\nnext');
    expect(lines).toEqual([
      [{ text: 'PASS', bold: true, tone: 'ok' }, { text: ' ' }, { text: 'FAIL', tone: 'bad' }],
      [{ text: 'next' }],
    ]);
  });

  it('handles carriage-return overwrites, backspaces, and clear-screen (2J)', () => {
    expect(parseTerminalOutput('10%\r50%\r100%')).toEqual([[{ text: '100%' }]]);
    expect(parseTerminalOutput('ab\x08c')).toEqual([[{ text: 'ac' }]]);
    expect(parseTerminalOutput('old line\r\n\x1b[2Jfresh')).toEqual([[{ text: 'fresh' }]]);
  });

  it('writes where the cursor is: PowerShell redraws the typed line on every key (2026-12-14)', () => {
    const text = (raw: string, rows?: number) => parseTerminalOutput(raw, rows).map(l => l.map(s => s.text).join(''));
    // Absolute position, back by one, and column, each before the redrawn word.
    expect(text('PS> \x1b[93mw\x1b[?25l\x1b[1;5H\x1b[93mwh\x1b[?25h\x1b[1;5Hwho\x1b[1;5Hwhoami\x1b[0m\r\ndesktop-pc\\user\r\nPS> '))
      .toEqual(['PS> whoami', 'desktop-pc\\user', 'PS> ']);
    expect(text('PS> w\x1b[1Dwh\x1b[2Dwho')).toEqual(['PS> who']);
    expect(text('PS> wh\x1b[5Gwho')).toEqual(['PS> who']);
    // A shorter redraw erases the rest; delete, insert and erase characters.
    expect(text('PS> whoami\x1b[5Gls\x1b[K')).toEqual(['PS> ls']);
    expect(text('abcd\x1b[2G\x1b[2P')).toEqual(['ad']);
    expect(text('ad\x1b[2G\x1b[2@bc')).toEqual(['abcd']);
    expect(text('abcd\x1b[1G\x1b[2X')).toEqual(['  cd']);
    // Absolute rows count from the top of the visible screen once output scrolls.
    expect(text('a\r\nb\r\nc\x1b[1;1Hz', 2)).toEqual(['a', 'z', 'c']);
    // Styles survive an overwrite in the middle of a line.
    expect(parseTerminalOutput('\x1b[32mok\x1b[0m!\x1b[1G\x1b[31mX')).toEqual([[{ text: 'X', tone: 'bad' }, { text: 'k', tone: 'ok' }, { text: '!' }]]);
  });

  it('reads output that arrives in pieces as if it came at once, and keeps the lines that did not change', () => {
    const raw = '\x1b]0;PowerShell\x07PS> \x1b[93mw\x1b[1Dwh\x1b[0m\r\n\x1b(Bone\r\n\x1b[1;32mtwo\x1b[0m\tthree\x1b[5Gx\r\n50%\r100%\x1b[K\r\n\x1b]0;end\x1b\\a\x08b\x1b[2;1Hz';
    for (let size = 1; size < 9; size++) {
      const read = terminalReader();
      for (let end = size; end < raw.length; end += size) read(raw.slice(0, end), 4);
      expect(read(raw, 4)).toEqual(parseTerminalOutput(raw, 4));
    }
    const read = terminalReader();
    const first = read('one\r\ntwo\r\nthr', 24), next = read('one\r\ntwo\r\nthree\r\n\x1b[3', 24);
    expect(next.map((l, i) => l === first[i])).toEqual([true, true, false, false]);
    // A title that is not complete yet is no text.
    expect(read('one\r\ntwo\r\nthree\r\n\x1b[31mred\x1b]0;tit', 24)[3]).toEqual([{ text: 'red', tone: 'bad' }]);
    // Cleared, or another height: read anew.
    expect(read('new', 24)).toEqual([[{ text: 'new' }]]);
    expect(read('a\r\nb\r\nc\x1b[1;1Hz', 2)).toEqual(parseTerminalOutput('a\r\nb\r\nc\x1b[1;1Hz', 2));
  });

  it('drops the oldest output a quarter at a time, from the start of a line', () => {
    const line = `\x1b[31m${'x'.repeat(90)}\x1b[0m\r\n`;
    let buffer = '', cuts = 0;
    for (let i = 0; i < 4000; i++) {
      const next = appendOutput(buffer, line);
      if (next.length < buffer.length) { cuts++; expect(next.startsWith('\x1b[31m')).toBe(true); }
      buffer = next;
      expect(buffer.length).toBeLessThanOrEqual(128 * 1024);
    }
    expect(cuts).toBeLessThan(15);
    expect(buffer.length).toBeGreaterThan(95 * 1024);
  });

  it('encodes control, navigation, and printable keys while preserving selection copy', () => {
    expect(encodeTerminalKey({ key: 'Enter', ctrlKey: false, altKey: false, shiftKey: false })).toBe('\r');
    expect(encodeTerminalKey({ key: 'ArrowUp', ctrlKey: false, altKey: false, shiftKey: false })).toBe('\x1b[A');
    expect(encodeTerminalKey({ key: 'c', ctrlKey: true, altKey: false, shiftKey: false }, false)).toBe('\x03');
    expect(encodeTerminalKey({ key: 'c', ctrlKey: true, altKey: false, shiftKey: false }, true)).toBe(null);
    expect(encodeTerminalKey({ key: 'v', ctrlKey: true, altKey: false, shiftKey: false })).toBe(null);
    expect(encodeTerminalKey({ key: 'a', ctrlKey: false, altKey: false, shiftKey: false })).toBe('a');
  });
});

describe('a protected terminal', () => {
  it('reads plain lines without colours or trailing blanks', () => {
    expect(terminalText('\x1b[32mok\x1b[0m  \r\nnext\r\n\r\n')).toEqual(['ok', 'next']);
  });
  it('knows a bare prompt from a running command', () => {
    expect(atPrompt(['PS C:\\app> '])).toBe(true);
    expect(atPrompt(['C:\\app>'])).toBe(true);
    expect(atPrompt(['me@box:~/app$'])).toBe(true);
    expect(atPrompt(['~/app $'])).toBe(true);
    // A command still printing, or one typed at the prompt: ask before closing.
    expect(atPrompt(['PS C:\\app> npm run dev', '  ready on port 5173'])).toBe(false);
    expect(atPrompt(['PS C:\\app> npm te'])).toBe(false);
    expect(atPrompt(['Total: 5 items'])).toBe(false);
    expect(atPrompt([])).toBe(false);
  });

  it('takes the core\'s answer over the output guess, and guesses only when the core cannot tell', () => {
    const idle = 'PS C:\\app> ';
    const printing = 'PS C:\\app> npm run dev\r\n  ready on port 5173\r\n';
    expect(commandRunning(true, idle)).toBe(true); // a program runs behind a prompt-looking line
    expect(commandRunning(false, printing)).toBe(false); // the dev server's output ended but nothing runs
    expect(commandRunning(null, idle)).toBe(false);
    expect(commandRunning(null, printing)).toBe(true);
  });
  it('mentions the recent output in a fence, without the bare prompt', () => {
    const raw = 'PS C:\\app> npm test\r\n\x1b[31m1 failed\x1b[0m\r\nPS C:\\app> ';
    expect(mentionOutput(raw)).toBe('Output from the project terminal:\n```text\nPS C:\\app> npm test\n1 failed\n```');
  });
  it('keeps the newest lines and says it cut', () => {
    const raw = Array.from({ length: 10 }, (_, i) => `line ${i}`).join('\r\n');
    expect(mentionOutput(raw, { lines: 3, chars: 1000 })).toBe('Output from the project terminal (last 3 lines):\n```text\nline 7\nline 8\nline 9\n```');
    expect(mentionOutput(raw, { lines: 50, chars: 14 })).toContain('(last 2 lines)');
  });
  it('uses a longer fence when the output has one, and nothing for an empty pane', () => {
    expect(mentionOutput('```js\r\nx\r\n```')).toContain('````text');
    expect(mentionOutput('')).toBeNull();
    expect(mentionOutput('PS C:\\app> ')).toBeNull();
  });
  it('parses reverse video, background tones, cursor coordinates, and readline/Fn keys', () => {
    const read = terminalReaderWithCursor();
    const { lines, cursor } = read('\x1b[7;42mOK\x1b[27;49m\r\nabc\x1b[1D', 24);
    expect(lines[0][0]).toMatchObject({ text: 'OK', inverse: true, bg: 'ok' });
    expect(cursor).toEqual({ row: 1, col: 2 });
    expect(encodeTerminalKey({ key: 'a', ctrlKey: true, altKey: false, shiftKey: false })).toBe('\x01');
    expect(encodeTerminalKey({ key: 'e', ctrlKey: true, altKey: false, shiftKey: false })).toBe('\x05');
    expect(encodeTerminalKey({ key: 'PageUp', ctrlKey: false, altKey: false, shiftKey: false })).toBe('\x1b[5~');
    expect(encodeTerminalKey({ key: 'Tab', ctrlKey: false, altKey: false, shiftKey: true })).toBe('\x1b[Z');
    expect(encodeTerminalKey({ key: 'F5', ctrlKey: false, altKey: false, shiftKey: false })).toBe('\x1b[15~');
  });
});
