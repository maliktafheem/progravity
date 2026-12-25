import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './styles.css';
import { connect } from './tauri';
import { applyTheme, prefs } from './theme';

// `bridge` is a live binding: nothing calls the core before connect() has set it.
await connect();
const root = createRoot(document.getElementById('root')!);
const view = new URLSearchParams(location.search).get('view');
if (view === 'ask') {
  // The message box over other programs: a small window of its own too.
  applyTheme(prefs.get('progravity.theme', 'system'));
  document.documentElement.dataset.view = 'ask';
  const { Ask } = await import('./Ask');
  root.render(<StrictMode><Ask /></StrictMode>);
} else if (view === 'tray') {
  // The tray's menu window: the theme the main window saved, nothing else of the app.
  // Dynamic imports keep the main workspace out of the tray's JS chunk.
  applyTheme(prefs.get('progravity.theme', 'system'));
  document.documentElement.dataset.view = 'tray';
  const { Tray } = await import('./Tray');
  root.render(<StrictMode><Tray /></StrictMode>);
} else {
  const [{ App }, { RootSafe }, store] = await Promise.all([import('./App'), import('./RootSafe'), import('./store')]);
  // For scripts/smoke.mjs, which drives this window over a test-only DevTools port: the same
  // actions the menus call. Scripts here could already reach the core's IPC, so this adds no reach.
  Object.assign(window, {
    progravity: {
      state: store.useApp.getState, setPerm: store.setPerm, setDraft: store.setDraft,
      newChat: store.newChat, pick: store.pick, pickFiles: store.pickFiles,
    },
  });
  applyTheme(store.useApp.getState().theme);
  root.render(<StrictMode><RootSafe><App /></RootSafe></StrictMode>);
  void store.start();
}
