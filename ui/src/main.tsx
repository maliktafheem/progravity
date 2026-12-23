import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import './styles.css';
import { connect } from './tauri';
import { App, applyTheme } from './App';
import { RootSafe } from './RootSafe';
import { newChat, pick, pickFiles, prefs, setDraft, setPerm, start, useApp } from './store';

// `bridge` is a live binding: nothing calls the core before connect() has set it.
await connect();
const root = createRoot(document.getElementById('root')!);
if (new URLSearchParams(location.search).get('view') === 'tray') {
  // The tray's menu window: the theme the main window saved, nothing else of the app.
  applyTheme(prefs.get('progravity.theme', 'system'));
  document.documentElement.dataset.view = 'tray';
  const { Tray } = await import('./Tray');
  root.render(<StrictMode><Tray /></StrictMode>);
} else {
  // For scripts/smoke.mjs, which drives this window over a test-only DevTools port: the same
  // actions the menus call. Scripts here could already reach the core's IPC, so this adds no reach.
  Object.assign(window, { progravity: { state: useApp.getState, setPerm, setDraft, newChat, pick, pickFiles } });
  applyTheme(useApp.getState().theme);
  root.render(<StrictMode><RootSafe><App /></RootSafe></StrictMode>);
  void start();
}
