# Changelog

What changed for people who use Progravity. Each version's section is what `scripts/release.mjs` checks for before a release.

## Unreleased

- The sign-in screen no longer shows two full stops after its first sentence.

## 1.0.1

- Shorter, clearer replies: Gemini starts with the result, says plainly what failed or what it did not check, and points to code by file and line instead of pasting it.
- The folder picker has a New folder button, so you can make a project folder without leaving the app.
- A reply that made a new file now says Created instead of Edited.
- When the quick tunnel closes, the message says why: Cloudflare is limiting new quick tunnels from your network for now, or the tunnel could not reach Cloudflare. Progravity still tries again by itself.
- A Google account that has never used Gemini gets a clear message instead of a vague error. Gemini's window stays open after sign-in until you finish its welcome steps, then Progravity continues by itself.
- Uninstalling with Delete the application data ticked now also removes Windows' notification settings for Progravity and its notification entry.
- The stable address refuses an address that keeps failing to sign in, for a minute at a time. Gemini's own calls are never limited. Progravity updates your relay by itself, and Settings no longer keeps saying an update is available after it has finished.
- Releases are now listed on Progravity's own GitHub page, and the app checks there for updates.
- Small interface fixes: steadier text sizes, quicker hover colours, percentages written the same way everywhere, arrow keys in the selected-chats bar, a screen reader hears "Nothing new from Gemini" once instead of every minute, and in Windows contrast themes a new reply's dot is a ring, so it no longer looks like a chat that waits for you.
- Keyboard and accessibility fixes: pressing Enter to save an edited queued message no longer opens the edit again; the folded sidebar and panel close when Tab moves past their end; at very large text sizes the title bar keeps its window buttons on screen and a queued file's buttons wrap instead of running off the edge; in Windows contrast themes the conversation's focus ring is no longer cut off and a finished reply's row shows one ring instead of two.

## 1.0.0

The first public release of Progravity, a Windows app that turns the Gemini website into a coding agent for your projects, using the Google AI Pro plan you already have. Progravity is free and open source under the MIT licence.

### Getting started
- Progravity signs in to Gemini with your Google account in its own hidden window and connects by itself when it starts. No API key and no browser to keep open.
- The first screen says where Gemini works and that its commands run with your Windows rights. A project with no instructions file gets a suggestion to create AGENTS.md.
- If something stops the start, the window explains what happened, with details you can copy and the actions that fix it.
- An optional stable address, a free relay on your own Cloudflare account, makes later starts connect in about a second. Its token stays encrypted on your computer, and Settings can forget it.
- The installer is not code signed yet, so Windows SmartScreen warns before it runs: choose More info, then Run anyway.
- Progravity has its own logo: a planet with a moon on a tilted orbit, in amber and orange.

### Chats and projects
- Add your project folders and keep chats per project. Chats can be renamed, pinned, moved to another project, archived, and selected several at a time.
- Gemini reads, searches, edits and writes files in your project and runs commands, and you watch each step as it happens.
- Five modes decide what Gemini may do on its own: Plan, Ask first, Accept edits, Auto and Full access. Approvals show the exact change or command, and you can deny with a reason that Gemini sees.
- Permission rules let you always allow or always deny a kind of action, globally or for one project.
- Gemini can ask you questions and propose a plan on cards in the chat. It waits for your answer however long it takes.
- While Gemini works you can steer it with a new message or queue messages for later. Queued messages wait across a restart until you resume them.
- Each reply lists the files it changed with their diffs. You can comment on diff lines, undo a reply's file edits, or go back to an earlier point in the chat.
- Attach files and paste images. Gemini can look at images, PDFs and screenshots while it works.
- Long chats move to a fresh Gemini conversation with a summary, either when they get full or when you type /compact.
- Subagents: Gemini can start up to three helpers at once, each with its own view in the side panel.
- Goal mode keeps Gemini working towards a goal within a budget you set, and checks the result before it stops.
- Generate images and videos with /imagine and /video, after a confirmation that shows the quota they use.

### Commands, Git and the terminal
- Commands that run too long stop at a time limit. Stop ends every command its turn started, and you hear when a command finishes in the background.
- Named project actions, such as a test or build command, run with one approval and keep their results.
- The side panel shows the project's Git state. Stage whole files or single changes, commit and push, give a chat its own Git worktree, or ask for a review of your changes.
- A built-in terminal, which asks before it closes while a command is still running.

### Working with the app
- An activity panel beside the chat shows the plan, subagents, changed files, project files and Git.
- Find in chat (Ctrl+F), a searchable list of shortcuts (Ctrl+/), a command palette (Ctrl+K) and keys for the mode and model menus.
- Text size with Ctrl+= and Ctrl+-, light, dark and high contrast themes, Narrator support, and a layout for narrow windows.
- Notifications when a chat in the background needs you or finishes, and a tray icon. Closing the window can keep the app running in the tray.
- Gemini's usage limits show at the bottom of the sidebar. Messages sent at a limit wait and go out when the limit resets.
- Several Google accounts, with a switch to another account when one reaches its limit.
- Instructions for Gemini in AGENTS.md files, plus skills, saved commands and memory, all editable in Settings.
- Hooks, local MCP servers and scheduled project turns for people who want to extend the app.
- After a restart, chats that were interrupted are listed with Resume or Keep paused. They never resume by themselves.
- The app recovers by itself when its Gemini window crashes or stops responding.

### Privacy and updates
- The app keeps everything in one folder, `%USERPROFILE%\.progravity`, and Settings > Storage shows how much space it uses and can clear old undo history.
- A privacy notice in Settings explains what goes to Google and what stays on your computer.
- Updates are signed and installed from inside the app, with a note on what is new after an update.
- The uninstaller can remove your app data too.
