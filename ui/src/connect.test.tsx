// @vitest-environment jsdom
// Other apps that use Progravity as their agent: how to add it there, and what they may do.
import { afterEach, describe, expect, it } from 'vitest';
import { act } from 'react';
import { connectSteps } from './logic';
import { button, click, forget, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });
const open = async (search: string) => { const r = await renderApp(search); unmount = r.unmount; await settle(); return r; };
const part = () => document.querySelector('[data-setting="Other apps on this computer"]')!;
const toggle = (label: string) => part().querySelector(`[role="switch"][aria-label="${label}"]`);

it('gives each app the full path of the program, also one with spaces', () => {
  const program = 'C:\\Users\\Sam Lee\\Progravity\\progravity-cli.exe';
  expect(connectSteps('t3', program).find(s => s.copy)!.copy!.text).toBe(program);
  expect(connectSteps('other', program)[0].copy!.text).toBe(`"${program}" acp`);
  expect(JSON.parse(connectSteps('zed', program)[1].copy!.text)).toEqual({ agent_servers: { Progravity: { type: 'custom', command: program, args: ['acp'] } } });
  expect(JSON.parse(connectSteps('jetbrains', program)[1].copy!.text)).toEqual({ agent_servers: { Progravity: { command: program, args: ['acp'] } } });
});

describe('Settings, Connection', () => {
  const settings = async (search: string) => {
    const r = await open(search);
    await act(async () => { r.store.openSettings('connection'); });
    await settle();
    return r;
  };

  it('says when another computer has the account, and takes it back', async () => {
    const { core } = await settings('?s=chat&elsewhere&allowance&nametaken');
    expect(document.body.textContent).toContain('Another computer uses this Google account');
    expect(document.body.textContent).toContain('about 84% of Cloudflare’s free daily allowance');
    expect(document.body.textContent).toContain('it is not Progravity’s');
    let asked = 0;
    core('relay_link_again', () => { asked++; });
    await click(button('Link again'));
    expect(asked).toBe(1);
    expect(document.body.textContent).toContain('links itself to Gemini again');
  });

  it('sets up with one press, which says that it also turns the connection on', async () => {
    const copied: string[] = [];
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text: string) => { copied.push(text); } } });
    await settings('?s=chat');
    expect(toggle('Let other apps connect')!.getAttribute('aria-checked')).toBe('false');
    await click(button('Turn on and copy: Command'));
    await settle();
    expect(copied).toEqual([expect.stringMatching(/progravity-cli\.exe$/)]);
    expect(toggle('Let other apps connect')!.getAttribute('aria-checked')).toBe('true');
    expect(button('Copy: Command')).toBeTruthy();
  });

  it('does not copy a setup command when the connection failed to start', async () => {
    const copied: string[] = [];
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: async (text: string) => { copied.push(text); } } });
    const { core } = await settings('?s=chat');
    core('local_bridge_set', () => { throw 'Could not start the bridge.'; });
    await click(button('Turn on and copy: Command'));
    await settle();
    expect(copied).toEqual([]);
    expect(part().querySelector('[role="alert"]')!.textContent).toBe('Could not start the bridge.');
  });

  it('says what Full access of the other app means, and keeps the switch when it cannot be saved', async () => {
    const { core } = await settings('?s=chat&connected');
    expect(part().textContent).toContain('With T3 Code in Full access, Gemini changes files and runs commands without asking you.');
    const sent: unknown[] = [];
    core('local_bridge_set', a => { sent.push(a); throw 'The settings could not be saved.'; });
    await click(toggle('Approve commands in Progravity'));
    await settle();
    expect(sent).toEqual([{ enabled: true, askHere: true }]);
    expect(part().querySelector('[role="alert"]')!.textContent).toBe('The settings could not be saved.');
    expect(toggle('Approve commands in Progravity')!.getAttribute('aria-checked')).toBe('false');
  });
});
