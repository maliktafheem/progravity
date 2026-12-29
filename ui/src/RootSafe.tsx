// The last safety net: an error outside every guarded part (`Safe` in ui.tsx) would otherwise empty the whole
// window, its own title bar and Close button included. This page needs nothing of the app that failed.
import { Component, type ReactNode } from 'react';
import { bridge } from './tauri';
import { Button } from './ui';

const CAPTION = [
  { label: 'Minimize', run: () => bridge.win.minimize(), glyph: 'M0 5.5h10' },
  { label: 'Maximize', run: () => bridge.win.toggleMaximize(), glyph: 'M.5.5h9v9h-9z' },
  { label: 'Close', run: () => bridge.win.close(), glyph: 'M.5.5l9 9M9.5.5l-9 9' },
];

export class RootSafe extends Component<{ children: ReactNode }, { error: string | null; copied: boolean; reportCopied: boolean; reportError: string | null }> {
  state = { error: null as string | null, copied: false, reportCopied: false, reportError: null as string | null };
  static getDerivedStateFromError(e: unknown) { return { error: e instanceof Error ? `${e.name}: ${e.message}` : String(e) }; }
  componentDidCatch(e: unknown, info: { componentStack?: string | null }) { console.error('[RootSafe]', e, info.componentStack); }
  copyDetails = () => {
    const { error } = this.state;
    if (!error) return;
    navigator.clipboard?.writeText(error).then(() => this.setState({ copied: true })).catch(() => {});
  };
  copyReport = () => {
    this.setState({ reportError: null });
    bridge.invoke('diagnostic_report', {})
      .then(text => navigator.clipboard?.writeText(text).then(() => this.setState({ reportCopied: true })))
      .catch(e => this.setState({ reportError: String(e) }));
  };
  openFolder = () => {
    bridge.invoke('data_folder_open', {}).catch(e => this.setState({ reportError: String(e) }));
  };
  render() {
    const { error, copied, reportCopied, reportError } = this.state;
    if (error == null) return this.props.children;
    return (
      <div className="flex h-full flex-col bg-frame">
        <header className="titlebar flex h-9 shrink-0 items-stretch justify-between select-none"
          onMouseDown={e => { if (e.button === 0 && !(e.target as Element).closest('button')) bridge.win.startDragging(); }}>
          <span className="flex items-center pl-[18px] text-sm font-semibold">Progravity</span>
          <div className="flex" role="group" aria-label="Window">
            {CAPTION.map(c => (
              <button key={c.label} type="button" aria-label={c.label} onClick={c.run} className={`caption flex w-[46px] items-center justify-center text-text-2 ${c.label === 'Close' ? 'caption-close' : 'hover:bg-fill'}`}>
                <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1" aria-hidden="true"><path d={c.glyph} /></svg>
              </button>
            ))}
          </div>
        </header>
        <main role="alert" className="m-auto flex max-w-[460px] flex-col items-center px-6 pb-16 text-center">
          <h1 className="font-display text-lg font-semibold tracking-[-0.02em]">Something went wrong</h1>
          <p className="mt-2 text-sm leading-relaxed text-text-2">Progravity could not draw its window. Your chats are saved. Reload to go on.</p>
          <p className="mt-3 max-h-32 max-w-full overflow-auto rounded-lg border border-line bg-fill px-3 py-2 text-left font-mono text-xs break-words text-text-2">{error}</p>
          <div className="mt-5 flex flex-wrap justify-center gap-2">
            <Button variant="primary" autoFocus onClick={() => location.reload()}>Reload</Button>
            <Button onClick={this.copyDetails}>{copied ? 'Copied' : 'Copy details'}</Button>
            <Button onClick={this.copyReport}>{reportCopied ? 'Report copied' : 'Report a problem'}</Button>
            <Button variant="ghost" onClick={this.openFolder}>Open data folder</Button>
          </div>
          {reportError && <p className="mt-3 text-xs text-bad">{reportError}</p>}
        </main>
      </div>
    );
  }
}
