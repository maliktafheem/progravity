import { describe, expect, it } from 'vitest';
import { atPrompt, commandRunning, encodeTerminalKey, mentionOutput, parseTerminalOutput, terminalText } from './terminal';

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
});
