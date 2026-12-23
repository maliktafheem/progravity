// @vitest-environment jsdom
// A chat whose file is damaged: listed with a mark, never silently gone, and it says where its file is.
import { afterEach, expect, it } from 'vitest';
import { button, click, forget, renderApp, settle } from './testing/dom';

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; forget(); });

it('a chat that cannot be read is marked, says why, and can be taken off the list', async () => {
  const { store, core, ...r } = await renderApp('?s=chat&unreadable');
  unmount = r.unmount;
  const row = () => [...document.querySelectorAll('[data-chat-row]')].find(b => b.textContent?.includes('Explain the tax'));
  expect(row()!.querySelector('[role="img"][aria-label="This chat could not be read"]')).not.toBeNull();
  await click(row()!);
  await settle();
  expect(store.useApp.getState().chat).toBeNull();
  const said = document.querySelector('[role="alert"]')!.textContent!;
  expect(said).toContain('its file is damaged');
  expect(said).toContain('.progravity\\history\\chats\\Qm7TxPz4LkVa.json');
  // Deleting takes it off the list; there is nothing to undo.
  const gone: string[] = [];
  core('chat_delete', (a: { id: string }) => { gone.push(a.id); });
  await store.deleteChat('c3');
  await settle();
  expect(gone).toEqual(['c3']);
  expect(button('Undo')).toBeNull();
});
