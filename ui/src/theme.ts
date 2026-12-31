// Tiny shared theme & localStorage helper: imported by both the main window and the lightweight
// frameless tray popup (`?view=tray`) so the tray never bundles the main application.

/** Settings chooses the theme; "system" leaves it to Windows (CSS media query). */
export function applyTheme(theme: string) {
  if (theme === 'light' || theme === 'dark') document.documentElement.dataset.theme = theme;
  else delete document.documentElement.dataset.theme;
}

// Per-viewer conveniences in localStorage. Reads and writes can fail (private mode, blocked storage).
export const prefs = {
  get<T>(k: string, d: T): T { try { return (JSON.parse(localStorage.getItem(k) ?? 'null') as T) ?? d; } catch { return d; } },
  /** False when it could not be kept. Only text that the user wrote is worth a word about it (store.ts `keepText`). */
  set(k: string, v: unknown): boolean { try { localStorage.setItem(k, JSON.stringify(v)); return true; } catch { return false; } },
};

function migratePrefs() {
  const keys: string[] = [];
  try {
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i);
      if (key?.startsWith('gos.')) keys.push(key);
    }
    localStorage.removeItem('progravity.goals'); // the core keeps them now
  } catch { /* storage is unavailable */ }
  for (const old of keys) {
    try {
      const value = localStorage.getItem(old);
      if (value === null) continue;
      const key = `progravity.${old.slice('gos.'.length)}`;
      if (localStorage.getItem(key) === null) localStorage.setItem(key, value);
      localStorage.removeItem(old);
    } catch { /* leave this preference for the next load */ }
  }
}

migratePrefs();
