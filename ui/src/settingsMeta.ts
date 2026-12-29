// Settings section list and searchable setting names: kept separate from Settings.tsx so
// CommandPalette can search every setting without pulling all Settings pages into the main bundle.
import { BookOpen, Clock, Globe, HardDrive, Info, Play, ShieldCheck, SlidersHorizontal, Users } from 'lucide-react';
import type { SettingEntry } from './logic';
import type { SettingsSection } from './store';

export const SECTIONS: { id: SettingsSection; label: string; subtitle: string; icon: typeof Info }[] = [
  { id: 'general', label: 'General', subtitle: 'The look, notifications, and how Gemini works for you.', icon: SlidersHorizontal },
  { id: 'accounts', label: 'Accounts and usage', subtitle: 'The Google accounts Gemini runs on, how much of their limits is used, and what happens when one is reached.', icon: Users },
  { id: 'permissions', label: 'Permissions', subtitle: 'What Gemini may always do without asking, and what it may never do.', icon: ShieldCheck },
  { id: 'instructions', label: 'Instructions', subtitle: 'What Gemini reads in every chat, what it remembers, and your own commands, hooks and tools.', icon: BookOpen },
  { id: 'actions', label: 'Actions', subtitle: 'Build, test and lint commands with a name, which Gemini can run once you approve them.', icon: Play },
  { id: 'schedules', label: 'Schedules', subtitle: 'Tasks that run again and again while Progravity is open.', icon: Clock },
  { id: 'connection', label: 'Connection', subtitle: 'How Gemini reaches this app, and how other programs on this computer can use it.', icon: Globe },
  { id: 'storage', label: 'Storage and privacy', subtitle: 'Deleted chats, your data in one file, how much room it takes, and where it goes.', icon: HardDrive },
  { id: 'about', label: 'About', subtitle: 'Version, updates, keyboard shortcuts and help.', icon: Info },
];

/** What the search finds: each setting by its name on the page, with other words people use for it. */
export const SETTINGS: SettingEntry<SettingsSection>[] = [
  ['general', 'Theme', 'appearance dark light colour color system'], ['general', 'Text size', 'zoom larger smaller font'],
  ['general', 'Enter sends the message', 'ctrl enter new line keyboard'], ['general', 'Mode for new chats', 'permission default plan ask first accept edits'],
  ['general', 'When a reply ends', 'notifications finished done windows'], ['general', 'When Gemini asks for permission', 'notifications approval'], ['general', 'When Gemini has a question', 'notifications plan step'], ['general', 'Show how the answer starts', 'notifications preview text privacy lock screen'],
  ['general', 'Continue by itself', 'by itself wake build test watch'], ['general', 'Keep the computer awake', 'sleep power'], ['general', 'Also after a reply', 'awake sleep power long command build'], ['general', 'Subagents at once', 'parallel how many'], ['general', 'Own copies for subagents', 'worktree isolation git parallel copy of the project'],
  ['general', 'Shorten a chat at', 'chat memory compact tokens context long fresh conversation'], ['general', 'Let Gemini write notes first', 'chat memory compact snapshot summary'],
  ['general', 'Ask from anywhere', 'global shortcut hotkey quick entry message box'], ['general', 'Shortcut for it', 'global hotkey combination keys ask from anywhere'],
  ['general', 'Offer notes to remember', 'memory suggest keep'],
  ['general', 'Look in other chats', 'search past conversations history recall reference'],
  ['general', 'Keep chats in Gemini notebooks', 'history google notebook'], ['general', 'Keep running when the window is closed', 'tray close quit background'], ['general', 'Hardware acceleration', 'performance graphics card gpu memory smooth'],
  ['accounts', 'Google accounts', 'add switch remove sign in profile'], ['accounts', 'Usage', 'limit quota weekly current percent reset'], ['accounts', 'Switch accounts by itself', 'limit automatic'], ['accounts', 'Continue by itself after the reset', 'usage limit continue'],
  ['permissions', 'Rules', 'allow deny always never command web mcp tool'], ['permissions', 'Add a rule', 'allow deny new'],
  ['instructions', 'For every project', 'global instructions agents.md custom'], ['instructions', 'Sent with the next new chat', 'files agents.md claude.md gemini.md skills'],
  ['instructions', 'Memory', 'remember notes'], ['instructions', 'Answer styles', 'short concise explaining learning teaching tone personality'], ['instructions', 'Commands', 'slash prompts saved'], ['instructions', 'Hooks', 'pretooluse posttooluse stop sessionstart userpromptsubmit subagentstop notification scripts lifecycle'], ['instructions', 'MCP servers', 'tools external local stdio'],
  ['actions', 'Actions', 'checks scripts build test lint'], ['actions', 'Check after edits', 'automatic tests run by itself verify'], ['actions', 'Type errors after edits', 'language server diagnostics lsp typescript pyright rust-analyzer gopls clangd'], ['schedules', 'Schedules', 'automations cron recurring daily weekly tasks'],
  ['connection', 'Gemini', 'connected show window sign in'], ['connection', 'Stable address', 'relay cloudflare tunnel token url'], ['connection', 'Other apps on this computer', 'connect t3 code zed jetbrains intellij agent local bridge programs cli mcp acp tui pipe approve commands full access'],
  ['storage', 'Deleted chats', 'bin restore bring back trash'], ['storage', 'Export and import', 'backup move computer file'], ['storage', 'Space on this computer', 'disk size folder data'],
  ['storage', 'Remove leftovers', 'clean free up space'], ['storage', 'Clear undo history', 'free up space checkpoints'], ['storage', 'Where your data goes', 'privacy google cloudflare telemetry reviewers risk notice'],
  ['about', 'Updates', 'version new check automatically release'], ['about', 'Keyboard shortcuts', 'keys hotkeys'], ['about', 'Report a problem', 'bug help diagnostics log'],
];
export const sectionName = (id: SettingsSection) => SECTIONS.find(s => s.id === id)!.label;
