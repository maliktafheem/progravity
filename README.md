<div align="center">

<img src=".github/assets/icon.png" width="88" alt="Progravity logo">

# Progravity

**Use Gemini as a coding agent on Windows.**

A free, open-source AI coding agent for Windows, in the spirit of Claude Code and Codex, that runs on Gemini.<br>
Tell Gemini what you want in plain words. It reads your project, edits files and runs commands,<br>
and you see each step in the app. All you need is your Google account: no API key and no extra cost.

[![Download for Windows](https://img.shields.io/badge/Download_for_Windows-ff8a3d?style=for-the-badge&logo=windows&logoColor=white)](https://github.com/maliktafheem/progravity/releases/latest)

[![Version](https://img.shields.io/github/v/release/maliktafheem/progravity?label=version&color=ff8a3d)](https://github.com/maliktafheem/progravity/releases/latest)
[![Licence: MIT](https://img.shields.io/badge/licence-MIT-ff8a3d)](LICENSE)
[![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-ff8a3d)](#what-you-need)

<br>

<table>
<tr>
<td align="center">

### A Google AI plan from Jio or a student offer?<br>Get the models Antigravity locks.

Google Antigravity treats Jio, student and other trial plans as trials and locks Gemini's best coding models.<br>
The Gemini website gives your plan every model it includes, and Progravity works through the Gemini website.

**Gemini Helium with Google AI Plus, Gemini Neon with Pro, and Gemini Carbon with Ultra, whether you pay for the plan or got it free.**

</td>
</tr>
</table>

<br>

<a href="https://maliktafheem.github.io/progravity/#video"><img src=".github/assets/video.webp" width="800" alt="Watch Progravity in 25 seconds"></a>

<sub>Click to watch Progravity in 25 seconds, with music. Every screen is the app itself.</sub>

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/hero-dark.webp">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/hero-light.webp">
  <img src=".github/assets/hero-dark.webp" width="900" alt="A finished Progravity chat: Gemini added a --json flag to the export command and a test for it. Under the answer, a receipt says that 2 files changed, with Undo and Review, and that npm test passed after the last edit; the plan with every step done is on the right.">
</picture>

[Get started](#get-started) &ensp;|&ensp; [Features](#features) &ensp;|&ensp; [Privacy](#privacy) &ensp;|&ensp; [Questions](#questions) &ensp;|&ensp; [Website](https://maliktafheem.github.io/progravity/)

</div>

## What you get

- **All of your Gemini plan.** Progravity uses the Gemini website with your Google account, so you get every model your plan includes, also on Jio, student and trial plans. There is no API key and no bill per message.
- **Real work on your code.** Gemini opens and searches files, makes changes, runs your tests and builds, and keeps going until the task is finished.
- **Every step on screen.** Each file Gemini reads, each change and each command appears as it happens, next to a checklist of the plan. When Gemini is done, the steps fold into a list above its answer, so the answer is what you read first.
- **You decide how much it can do.** Gemini can only look, or ask you before each change, or work on its own. You choose.
- **Easy to undo.** **Undo** under a reply puts its file edits back as they were. What a command did stays.
- **Small and quiet.** Gemini runs in a hidden window inside the app. The whole app uses about 190 MB of memory when it is idle.

## How it works

```mermaid
flowchart LR
    A["You ask"] --> B["Gemini picks<br/>the next step"] --> C["Progravity checks<br/>your rules"] --> D["The step runs in<br/>your project folder"] --> E["You see<br/>the result"]
    D -. "until the task is done" .-> B
```

Gemini decides what to do. Progravity does it on your computer. Its file tools reach only the project folders you add, and a chat without a project gets an empty folder of its own. A command starts in that folder but runs with your Windows rights, so it can reach further. Every action goes through the app first, so you can see it, allow it or stop it.

## Get started

```mermaid
flowchart LR
    A["Install"] --> B["Privacy<br/>notice"] --> C["Instant connect<br/>(or Skip)"] --> D["Sign in<br/>to Google"] --> E["Add a<br/>project folder"] --> F["Ask"]
```

### 1. Install

Download `Progravity_<version>_x64-setup.exe` from the [releases page](https://github.com/maliktafheem/progravity/releases/latest) and run it. You don't need administrator rights. With WinGet it is `winget install Progravity.Progravity`; that version can be older, and the app then offers its update.

Windows may show **"Windows protected your PC"**. This happens because the app is new and does not have a paid code signing certificate yet. Click **More info**, then **Run anyway**.

### 2. Read the privacy notice

The first screen says what goes to Google, what stays on your PC and where your data lives. Nothing reaches Gemini or the internet before you continue.

### 3. Turn on instant connect, or skip it

Without this step, Progravity connects Gemini again each time you open it, which takes a minute or two. With it, the app is ready in about a second. It is free, you do it once, and it takes about 3 minutes. Progravity shows these steps right after the privacy notice. You can also click **Skip for now** and do them later under **Settings › Connection**. Progravity then restarts by itself once to link Gemini at the new address.

1. Make a free Cloudflare account at [dash.cloudflare.com/sign-up](https://dash.cloudflare.com/sign-up), if you don't have one.
2. In the Cloudflare dashboard, open **Workers & Pages** once. If it asks for a name, type any name.
3. In Progravity, click **Cloudflare's token form**. The form is already filled in.
4. Leave the end date under **TTL** empty, so the token does not expire. Click **Continue to summary**, then **Create Token**. Copy the token.
5. Paste the token into Progravity and click **Set up**.

Progravity keeps the token encrypted on your PC. It uses the token only to update its own small relay on your Cloudflare account. You can delete the token under **Settings › Connection**.

### 4. Sign in to Google

Sign in to your Google account in the window that opens. Progravity then connects Gemini by itself, which takes a minute or two the first time, and opens once everything works.

If the account has never used Gemini, Gemini's welcome steps appear in the same window. Finish them, and Progravity continues by itself.

### 5. Add a project folder

Choose a folder with your code. For a new project, click **New folder** in the folder picker. Just want to ask something? Skip this and start a chat under **Without a project**.

### 6. Ask

For example: *"Explain how this project is organised"* or *"Add a dark mode switch and test it"*.

### What you need

- Windows 10 or 11, 64-bit
- A Google account with Gemini. Google AI Pro or Ultra works best: Gemini then has its stronger models and can keep much more of a big project in mind. A plan you got through Jio, a student offer or a trial counts too.

## Features

See the [changelog](CHANGELOG.md) for the features included in your installed version.

### Start from a project

Click a project name to open its **Main chat**. The arrow folds the chat list. You can make an existing conversation the main one from its menu. Set a project goal to tell Gemini what matters. It gives context to this chat without starting work. Use **Goal mode** if you want Gemini to keep working toward an outcome.

The main chat can delegate substantial tasks. For larger jobs, review the proposed workers and press **Start** to run the ones you select. In an ordinary chat, ask for subagents or parallel work when you want them. Open a subagent to see its work and write to it yourself, also when it is done. A pull request it worked on is linked on its row.

### Work on your code

- Read and search project files. Press **Ctrl+K** to find a file by name. Gemini can return matching lines, paths or counts.
- Review a batch of edits in one approval. One edit can create or change up to 20 files together.
- Move, rename or delete individual files with Undo, including binary files up to 16 MB. For a rename that changes only the letter case on Windows, use an intermediate name.
- Gemini can use `run_script` to combine dependent tool calls into one round. Each call follows your permission settings and appears in the chat.
- Run builds, tests and scripts, with live output and a time limit
- Attach files to a message: pictures, PDFs, Word and Excel files, code, audio and video. Large files, such as a long video, upload in small pieces with a progress line, so the app stays light
- Ask Gemini for images, short videos and music for your project while it works, such as a logo, a hero clip or a game theme, saved as new files (or type `/imagine`, `/video` or `/music`). It makes them only when you ask
- **Deep research:** type `/deepresearch` and a question. Gemini writes a research plan you can change in plain words, then reads the web, and your files if you like, for 5 to 60 minutes while you keep working. Progravity saves the report with its sources in your project, and Gemini knows where it is when you ask about it.
- **Chats without a project:** ask anything under **Without a project**, no folder needed. Files such a chat makes stay in a folder of its own, and **Move to project** takes them into a project later
- Let Gemini take screenshots of your app to check its own work
- **Web research:** Gemini searches Google by itself when a question needs current facts. A line above the answer says how many pages it found, each claim gets a small number, and the pages it used are listed under the answer. It can also read a web page or a PDF you give it, such as documentation, a paper or an error message
- Add up to five other folders to a project, such as your docs or another project. Gemini only reads them until you allow changes there
- Gemini asks you a question with choices when it needs a decision from you
- Run a command yourself: start a message with `!`, such as `!git status`, also while Gemini works
- **Subagents** need [instant connect](#3-turn-on-instant-connect-or-skip-it) and use your Gemini allowance. Choose up to 15 at once in Settings; your own messages always go first. They go on by themselves until every step of their plan is done. After an update, you may be able to chat while the other connections finish linking. You can request a different available model and thinking level for each worker. Independent workers can run together, and one can wait for another’s result. In a project with Git 2.40 or newer, additional workers can use separate copies while changing files. Progravity brings changes back automatically when they fit. If a conflict remains, review the copy before discarding it. Installed dependencies can be shared across copies. **Pause** lets active workers finish their current step. **Continue** resumes them.
- Keep writing while workers run. Their cards show progress, and results can arrive together in one follow-up. For a read-only worker, save an agent with only reading tools.
- Open reports, spreadsheets, PDFs and images from the reply. A file listed after a command may also have been changed by you or another program during the reply.
- See at a glance that Gemini is working: one orange mark moves beside the reply and beside its chat in the sidebar
- **Type errors after an edit:** Gemini hears at once what an edit broke, from the project's language server (TypeScript 7, Pyright, rust-analyzer, gopls or clangd). Off until you switch it on for a project
- **Goal mode:** set a goal, and Gemini keeps working toward it for the number of turns you choose, also with the window closed. Before it counts as met, a second look has to prove it

<picture>
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/working-light.webp">
  <img src=".github/assets/working-dark.webp" width="900" alt="Gemini working: its steps so far, such as Created test/export-json.test.ts, and on the right the plan at 3 of 4 and the two files changed in this chat.">
</picture>

### Stay in control

Choose a mode in the message box. Each chat keeps its own. Review the exact command, even when Gemini explains its purpose.

If an approval for a command or edit is still waiting after 45 seconds, you can answer it later while the app stays open. A pending step has not run. Allow it once to run the original request. Progravity checks for newer file changes before replacing a file. Stopping the reply or quitting discards unanswered requests.

| Mode | What Gemini can do without asking |
| --- | --- |
| **Plan** | Read files and make a plan. It cannot edit files or run commands. |
| **Ask first** | Read files. It asks before each change and each command. This is the default. |
| **Accept edits** | Create, edit, move and delete files without asking. Commands still need approval unless already allowed. |
| **Auto** | Most things. It asks before risky commands, before touching sensitive files, and once before a program that is new to the project. |
| **Full access** | Project tools and screenshots run without asking. Image, video and music generation still need your confirmation. |

Your own **Always allow** rules count in every mode but Plan, and Gemini can save short notes about a project without asking.

<table>
<tr>
<td width="50%"><picture><source media="(prefers-color-scheme: light)" srcset=".github/assets/approval-light.webp"><img src=".github/assets/approval-dark.webp" alt="Progravity asks: Allow Gemini to run a command? The command is npm test, with Deny and Allow."></picture></td>
<td width="50%"><picture><source media="(prefers-color-scheme: light)" srcset=".github/assets/modes-light.webp"><img src=".github/assets/modes-dark.webp" alt="The mode menu over the message box: Plan, Ask first, Accept edits, Auto and Full access, each with what it allows."></picture></td>
</tr>
<tr>
<td align="center"><sub>Gemini asks before it runs a command</sub></td>
<td align="center"><sub>The five modes</sub></td>
</tr>
<tr>
<td width="50%"><picture><source media="(prefers-color-scheme: light)" srcset=".github/assets/undo-light.webp"><img src=".github/assets/undo-dark.webp" alt="Changed 2 files, and below: Undo the file edits from this reply? The files go back to how they were before it."></picture></td>
<td width="50%"><picture><source media="(prefers-color-scheme: light)" srcset=".github/assets/sources-light.webp"><img src=".github/assets/sources-dark.webp" alt="An answer from the web: Searched the web 2 times, numbered marks after the claims, and Sources: Wikipedia and the European Commission."></picture></td>
</tr>
<tr>
<td align="center"><sub>Undo puts a reply's file edits back</sub></td>
<td align="center"><sub>Web answers with their sources</sub></td>
</tr>
</table>

- **Rules:** always allow a command such as `npm test`, or always block something, for one project or for all of them.
- **A receipt under each reply:** which files changed, whether a check passed after the last edit, and what Undo does not take back. It comes from what the app recorded, not from what Gemini says.
- **Undo:** put a reply's file edits back, for as long as the chat keeps its copies of them. A file that changed since is replaced only if you say so. If an undo deletes a file the reply made, a copy is kept for 30 days and you can put it back.
- **Deleted chats:** a chat you delete is deleted in Gemini too, and stays in Progravity for 30 days. If it belongs to another of your Google accounts, Gemini deletes it when you next use that account. Bring it back with Undo, or in **Settings › Storage and privacy**.
- **Export and import:** take your projects, chats, settings and notes to another computer in one file, in **Settings › Storage and privacy**. The file is not encrypted, and your Google sign-in and permission rules are never in it.
- **Rewind:** go back to an earlier message. Take back the chat, the files or both, or start a new chat from that point (`/rewind`, or press Esc twice). In a Git project the files that commands changed can go back too, and you see first which ones do.
- **Protected files.** Built-in file tools exclude secrets and Git internals. Shell commands run with your Windows permissions and can reach outside the project. Review them carefully, especially before enabling Full access.

### Fit it into how you work

- A live checklist of the plan: what is done and what is next
- A list of changed files, with the exact lines. You can leave Gemini a comment on any line of a change or an open file
- A plan you can change before you approve it: other words, a crossed-out step, a note
- **Review my changes:** Gemini checks the changes and lists what it finds. Click **Fix this one** on any finding, or **Fix all**
- Review and stage changes, commit them, or give a chat its own Git worktree.
- For GitHub pull requests, install GitHub CLI (`gh`), sign in and click **Show** in the Git panel. You can open a pull request, read checks and reply to comments. **Fix with Gemini** sends the logs of the failed checks, or the conversation you chose, to the chat. **Keep fixing failing checks** watches for failures and runs at most in Auto mode. Review and push each fix yourself. Merge on GitHub.
- A project terminal with a visible cursor and keyboard navigation
- **Actions:** commands with a name, such as build or test, that Gemini can run once you allow them. Pick one to run by itself after Gemini's edits: when it fails, Gemini gets the output and fixes it
- **Schedules:** run a task at a set time
- Project instructions: Progravity reads `AGENTS.md`, skills, slash commands and memory files, so Gemini follows your project's rules. When you correct it, it can offer a note to keep for later chats. Skills you added to your Google account in Gemini apply too, and the reply says when one was used
- **Side questions:** type `/btw` and a question, also while Gemini works. The answer comes from the chat so far and is not added to it
- **Answer styles:** choose how Gemini answers in a chat: short, explaining its choices, or teaching you with a small part to write yourself. Add your own in Settings
- **Your other chats:** refer to earlier work, and Gemini finds the chat in the same project and reads it. You can switch this off
- Add more tools through MCP servers on your PC
- **Hooks:** run your own scripts before and after Gemini's steps, when a chat starts, before a message goes out, when a reply or a subagent ends, and with each notification. A script can stop a step or a message, tell Gemini something, or send it back to work. **Settings › Instructions › Hooks** lists every moment
- **Use it in other apps:** pick Progravity as the agent in T3 Code, Zed, JetBrains IDEs and other apps that take agents over the Agent Client Protocol (ACP). Models, modes, approvals, plans, questions, file changes, subagents and Gemini's thoughts show there, and so do Progravity's commands: type `/`, for example `/usage`, `/compact` or `/goal`. Turn it on under **Settings › Connection**, which also shows what to paste in each app. Progravity starts in the tray when needed. In an app without forms, confirm a new folder by resending your message with the displayed code on its own first line. If the other app cannot show all the arguments, review the approval in Progravity. Writing there while Gemini works steers the running reply, as in this window. That app's own mode decides what runs without asking. In T3 Code's Full access, Gemini changes files and runs commands without asking you
- **Command line:** `progravity-cli.exe`, installed beside the app, runs a message, a terminal view or an MCP server through the same connection

### Long sessions

- **Models:** choose Gemini's model and how hard it thinks in the message box. Progravity starts with the best model your account has.
- **Long chats:** a chat stays in one Gemini conversation, also when you come back after days. When it gets very long (about 900K tokens, and you can change that in **Settings › General**), Progravity continues it in a new one with a summary and Gemini's own notes. Gemini can still look up anything from earlier. Type `/compact` to do it yourself, with notes of your own. A ring in the message box shows how full the chat is.
- **Continue in a new chat:** start another chat from a summary of this one, which you can read and change first.
- **Several Google accounts:** switch with one click, or let Progravity switch when one account reaches its limit.
- **Tidy Gemini history:** each project's chats sit in their own Gemini notebook ("Progravity: " and the project's name), so they don't crowd your other Gemini chats. Delete a chat or remove a project in Progravity, and it is deleted in Gemini too. You can turn the notebooks off in **Settings › General**.
- **When Gemini does not answer:** Progravity sends your message again by itself, up to five times over about 18 minutes. The chat shows when the next try comes, and Stop ends the wait.
- **Usage limits.** The meter shows usage and reset times. Work goes on until the limit is really reached. At 100 %, Gemini web would answer on a much lighter model, so Progravity sends nothing then: it says so, and goes on after the reset or on another account. When Gemini cuts a reply short, eligible chats and workers can resume after the reset while Progravity stays open. After three consecutive resumptions, the app waits for you. Choose **Do not continue** for this reply or turn off **Continue by itself after the reset** in **Settings › Accounts and usage**. Queued messages have their own hold.
- **Long builds and tests:** Gemini can leave one running and end its reply. When it is done, Gemini reads the result and goes on by itself. It can also watch a log or a dev server and act on an error as it appears, or set a time to look again. Such a command goes on while Progravity updates or after it crashed, and when you quit, Progravity asks whether to stop it. Work goes on by itself while it gets somewhere, and waits for you after three replies in a row without a new step. You can turn this off in **Settings › General**.
- **After a crash, an update or a restart of Windows,** Progravity goes on where it was: with the reply, its subagents and the messages that waited. What you stopped yourself, and everything open when you quit, waits for you.
- **After a long task,** a short report under the answer says how it ended, what still fails, which files changed and what it waited for.
- **While you are away:** switch on in Settings that a question nobody answers for ten minutes takes the choice Gemini recommends. Permissions and plans always wait for you.
- **Several chats at once:** write in another chat while one works, and both go on, each in its own mode. With instant connect, up to 16 chats can work together for each Google account; each connection after the fourth is added the first time it is needed, in about half a minute. Chats share the project folder. When one would change a file another chat is changing, it moves into its own copy by itself, and its changes come back when the other chat is done.
- **Queue and steer:** type your next message while Gemini works, or send a correction in the middle of a task. Move waiting messages up or down, also ahead of another chat's.
- **Tray and notifications:** close the window and Progravity keeps running. It tells you when Gemini finishes or needs you.
- **Ask from anywhere:** Alt+Shift+Space opens a small message box over any program and starts a new chat from it. You can change the shortcut
- Answers show formulas as real maths, and tables, lists and code as Gemini writes them
- Light and dark themes that follow Windows, text size, a sidebar and panel you can widen by dragging their edge, find in chat (Ctrl+F), one search for chats, messages, pull requests, settings and actions (Ctrl+K), and a list of keyboard shortcuts (Ctrl+/).
- Keyboard shortcuts and support for Windows contrast themes
- **Updates.** Check for updates in **Settings › About**. When you choose to install an update, Progravity verifies its signature before restarting.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/new-chat-dark.webp">
  <img src=".github/assets/new-chat-light.webp" width="900" alt="The new chat screen: What should Gemini work on?, the message box, the project it works in, and suggestions.">
</picture>

## Privacy

- **What Gemini receives.** Your files live on your PC. Messages, attachments, file contents read by tools, screenshots and command output can go to Google as part of your Gemini chats. Using **Fix with Gemini** can also send check logs or review comments.
- **Your Google sign-in stays in Progravity's Gemini window.** It is not written to logs and not sent anywhere else.
- **No Progravity account or analytics.** Automatic update checks contact GitHub at startup, every 15 minutes while the app runs and when you come back to its window. Turn them off in **Settings › About**. Selecting **Show** under **Pull request** enables GitHub lookups through your signed-in GitHub CLI.
- **Project access.** Built-in file tools use the selected project and any other folders you add, which are read only until you allow changes. Chats without a project have their own folder. Shell commands run with your normal Windows rights.
- **One data folder.** Chats and settings are in `.progravity` in your user folder. To remove everything, uninstall from **Windows Settings › Apps** and tick **Delete the application data**.

The full list is in the app under **Settings › Storage and privacy** and in the [privacy policy](https://maliktafheem.github.io/progravity/privacy/).

## Questions

<details>
<summary><b>Is it free?</b></summary>
<br>
Yes. Progravity is free and open source. It uses your Google account and the normal usage limits of your Gemini plan. There is nothing else to pay.
</details>

<details>
<summary><b>I got a Google AI plan through Jio or a student offer. Do I get its best models?</b></summary>
<br>
Yes. Progravity uses the Gemini website, which gives your plan the same models as the Gemini app: Gemini Helium with Google AI Plus, Gemini Neon with Pro, and Gemini Carbon as well with Ultra. Google Antigravity treats these plans as trials and locks those models, but the Gemini website does not.
</details>

<details>
<summary><b>How is it different from Antigravity, Gemini CLI, Claude Code or Codex?</b></summary>
<br>
They are all coding agents. Claude Code and Codex need a Claude or ChatGPT plan. Antigravity and Gemini CLI are Google's own tools and count your plan their own way: Antigravity treats Jio, student and other trial plans as trials, with fewer models. Progravity works through the Gemini website with the Google account you already have, so you get the models and limits your plan shows there. It is a Windows desktop app, not a terminal tool or an editor, and it works with any editor you like.
</details>

<details>
<summary><b>Why does Windows warn me when I install it?</b></summary>
<br>
Windows warns about new apps that do not have a paid code signing certificate. Progravity's own updates are signed, and the app checks them before it installs them. Click <b>More info</b>, then <b>Run anyway</b>.
</details>

<details>
<summary><b>Does it use my Gemini limits?</b></summary>
<br>
Yes, the same way chats on the Gemini website do. The meter in the bottom-left corner shows how much is used and when it resets. Images, videos, music and deep research also count toward your plan's own allowances for them, and a video uses much more of the meter than a normal message. If you add more than one Google account, Progravity can move to the next one when a limit is reached.
</details>

<details>
<summary><b>What does Progravity do to my Gemini history?</b></summary>
<br>
Progravity's chats appear in Gemini like any other chat. To keep them apart from yours, it puts each project's chats in a Gemini notebook named "Progravity: " and the project, and chats without a project in "Progravity: Chats". Gemini notebooks also show up in NotebookLM. Progravity never uses a notebook's instructions, sources or memory, so answers stay the same. When you delete a chat or remove a project in Progravity, Gemini deletes it too, notebook included. Your other Gemini chats are never touched. To keep the normal history, turn the notebooks off in <b>Settings › General</b>; work, school and under-18 accounts have no notebooks.
</details>

<details>
<summary><b>Can Gemini break my project?</b></summary>
<br>
In <i>Ask first</i> mode it asks before each edit and each command, unless you made a rule that allows it. You can undo a reply's file edits, but not what a command did. If you use Git, you can also review every change before you keep it.
</details>

<details>
<summary><b>Do I need to keep a browser open?</b></summary>
<br>
No. Gemini runs in a hidden window inside Progravity.
</details>

<details>
<summary><b>How do I update Progravity?</b></summary>
<br>
Open <b>Settings › About</b> and select <b>Check now</b>. An unsuccessful check does not tell you whether a newer build exists. If the request times out, try again later. You can keep your data and current installation. When a new version is out, an <b>Update</b> button appears at the top of the window (Progravity checks when it starts and every 15 minutes). Click it to open <b>Settings › About</b>, then choose <b>Restart to update</b>. Progravity checks the update's signature, installs it and restarts. Your chats, settings and Google sign-in stay. If Gemini is still working or messages are waiting in the queue, Progravity says so and does not restart. Choose <b>Restart to update</b> again when they are done.

When an update changes the tools available to Gemini, each connection refreshes in the background. You can start work as soon as the main connection is ready. A worker connection may take longer.

When you first upgrade from 1.0.12 or earlier, Progravity saves each chat in a separate file. The old <code>chats.json</code> stays on your PC for rollback. It can still contain chats you delete later. Version 1.0.12 sees the history as it was at the upgrade.
</details>

<details>
<summary><b>What happens when Google changes the Gemini website?</b></summary>
<br>
Parts of Progravity may stop working until an update fixes them. Progravity checks for updates when it starts and every 15 minutes, so a fix reaches you soon after it is released.
</details>

<details>
<summary><b>Where do I get help?</b></summary>
<br>
Open an <a href="https://github.com/maliktafheem/progravity/issues">issue</a>. In the app, <b>Settings › About › Report a problem</b> makes a report you can copy into the issue. The app does not send it by itself.
</details>

## Open source

Progravity is open source under the [MIT licence](LICENSE). Bug reports and pull requests are welcome. [CHANGELOG.md](CHANGELOG.md) lists the changes in each version.

To build it yourself, you need Windows, [Rust](https://rustup.rs/) and [Node.js](https://nodejs.org/) 24:

```powershell
npm ci
npm --prefix ui ci
npm run build:fast
```

The app is then `src-tauri\target\fast-release\progravity.exe`. For an installer with the small, fully optimised build that releases use, run `npm run build:local`; it takes several minutes. (Plain `npm run build` also signs the installer for the app's updater, so it stops without the project's private key.)

<br>

<sub>Progravity is an independent project. It is not made by, connected to or approved by Google or Cloudflare. Gemini and Google Antigravity are Google's products. Progravity works by using the Gemini website, which may go against Google's terms. Use it at your own risk. The token counter uses Google's Gemma 4 tokenizer under the Apache License 2.0.</sub>
