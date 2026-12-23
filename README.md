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

https://github.com/user-attachments/assets/9cbd2f0d-3827-4e0a-ad67-288ffbc793d1

<sub>Progravity in 25 seconds, with music (turn the sound on). Every screen is the app itself.</sub>

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/hero-dark.webp">
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/hero-light.webp">
  <img src=".github/assets/hero-dark.webp" width="900" alt="A finished Progravity chat: Gemini added a --json flag to the export command and a test for it. The answer, the command it ran and Changed 2 files with Undo are in the middle; the plan with every step done is on the right.">
</picture>

[Get started](#get-started) &ensp;|&ensp; [Features](#features) &ensp;|&ensp; [Privacy](#privacy) &ensp;|&ensp; [Questions](#questions) &ensp;|&ensp; [Website](https://maliktafheem.github.io/progravity/)

</div>

## What you get

- **All of your Gemini plan.** Progravity uses the Gemini website with your Google account, so you get every model your plan includes, also on Jio, student and trial plans. There is no API key and no bill per message.
- **Real work on your code.** Gemini opens and searches files, makes changes, runs your tests and builds, and keeps going until the task is finished.
- **Every step on screen.** Each file Gemini reads, each change and each command appears as it happens, next to a checklist of the plan. When Gemini is done, the steps fold into a list above its answer, so the answer is what you read first.
- **You decide how much it can do.** Gemini can only look, or ask you before each change, or work on its own. You choose.
- **Easy to undo.** One click puts back all the file changes from a reply.
- **Small and quiet.** Gemini runs in a hidden window inside the app. The whole app uses about 190 MB of memory when it is idle.

## How it works

```mermaid
flowchart LR
    A["You ask"] --> B["Gemini picks<br/>the next step"] --> C["Progravity checks<br/>your rules"] --> D["The step runs in<br/>your project folder"] --> E["You see<br/>the result"]
    D -. "until the task is done" .-> B
```

Gemini decides what to do. Progravity does it on your computer, and only in the project folders you add (a chat without a project gets an empty folder of its own). Every action goes through the app first, so you can see it, allow it or stop it.

## Get started

```mermaid
flowchart LR
    A["Install"] --> B["Privacy<br/>notice"] --> C["Instant connect<br/>(or Skip)"] --> D["Sign in<br/>to Google"] --> E["Add a<br/>project folder"] --> F["Ask"]
```

### 1. Install

Download `Progravity_<version>_x64-setup.exe` from the [releases page](https://github.com/maliktafheem/progravity/releases/latest) and run it. You don't need administrator rights.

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

Choose a folder with your code. For a new project, click **New folder** in the folder picker. Just want to ask something? Skip this and start a chat under **Chats**, without a project.

### 6. Ask

For example: *"Explain how this project is organised"* or *"Add a dark mode switch and test it"*.

### What you need

- Windows 10 or 11, 64-bit
- A Google account with Gemini. Google AI Pro or Ultra works best: Gemini then has its stronger models and can keep much more of a big project in mind. A plan you got through Jio, a student offer or a trial counts too.

## Features

### Work on your code

- Read, search, change and create files anywhere in the project
- Run builds, tests and scripts, with live output and a time limit
- Attach files to a message: pictures, PDFs, Word and Excel files, code, audio and video. Large files, such as a long video, upload in small pieces with a progress line, so the app stays light
- Ask Gemini for images, short videos and music for your project while it works, such as a logo, a hero clip or a game theme, saved as new files (or type `/imagine`, `/video` or `/music`). It makes them only when you ask
- **Deep research:** type `/deepresearch` and a question. Gemini writes a research plan you can change in plain words, then reads the web, and your files if you like, for 5 to 60 minutes while you keep working. Progravity saves the report with its sources in your project, and Gemini knows where it is when you ask about it.
- **Chats without a project:** ask anything under **Chats**, no folder needed. Files such a chat makes stay in a folder of its own, and **Move to project** takes them into a project later
- Let Gemini take screenshots of your app to check its own work
- **Web research:** Gemini searches Google by itself when a question needs current facts. A line above the answer says how many pages it found, each claim gets a small number, and the pages it used are listed under the answer. It can also read a web page or a PDF you give it, such as documentation, a paper or an error message
- Add up to five read-only folders to a project, such as your docs or another project, for Gemini to read but not change
- Gemini asks you a question with choices when it needs a decision from you
- Run a command yourself: start a message with `!`, such as `!git status`
- **Subagents:** ask Gemini to split a big task, and it hands parts to subagents, up to three at the same time (you choose how many in Settings). They need [instant connect](#3-turn-on-instant-connect-or-skip-it). You can name a model and thinking level for each. Subagents follow your chat's mode and use your Gemini allowance. You can go on writing in the chat while they work. For one that only reads, save an agent whose tool list has only reading tools
- See at a glance that Gemini is working: the Orbit mark beside the message box moves, even when you have scrolled away from the latest reply
- **Goal mode:** set a goal, and Gemini keeps working until it is met

<picture>
  <source media="(prefers-color-scheme: light)" srcset=".github/assets/working-light.webp">
  <img src=".github/assets/working-dark.webp" width="900" alt="Gemini working: its steps so far, such as Wrote test/export-json.test.ts, and on the right the plan at 3 of 4 and the two files changed in this chat.">
</picture>

### Stay in control

Choose a mode in the message box. Each chat keeps its own:

| Mode | What Gemini can do without asking |
| --- | --- |
| **Plan** | Read files and make a plan. It cannot change anything. |
| **Ask first** | Read files. It asks before each change and each command. This is the default. |
| **Accept edits** | Read and change files. It asks before commands. |
| **Auto** | Most things. It asks before risky commands, before touching sensitive files, and once before a program that is new to the project. |
| **Full access** | Project tools and screenshots run without asking. Image, video and music generation still need your confirmation. |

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
<td align="center"><sub>One click undoes a reply's file changes</sub></td>
<td align="center"><sub>Web answers with their sources</sub></td>
</tr>
</table>

- **Rules:** always allow a command such as `npm test`, or always block something, for one project or for all of them.
- **Undo:** put back every file change from a reply with one click. If an undo deletes a file the reply made, a copy is kept for 30 days and you can put it back.
- **Deleted chats:** a chat you delete is gone from Gemini at once, but stays in Progravity for 30 days. Bring it back with Undo, or in **Settings › Storage**.
- **Export and import:** take your projects, chats, settings and notes to another computer in one file, in **Settings › Storage**. The file is not encrypted, and your Google sign-in and permission rules are never in it.
- **Rewind:** go back to an earlier message. Take back the chat, the files or both, or start a new chat from that point (`/rewind`, or press Esc twice).
- **Protected files:** in every mode, Gemini cannot open `.env` files, SSH keys, cloud logins, certificates, your Git folder or Progravity's own folder. In Auto mode, a command that touches them asks you first.

### Fit it into how you work

- A live checklist of the plan: what is done and what is next
- A list of changed files, with the exact lines, where you can leave comments for Gemini
- **Review my changes:** Gemini checks the changes and lists what it finds. Click **Fix this one** on any finding
- Git in the app: see changes, stage only the parts you want, and give a chat its own copy of the project
- A terminal in the app
- **Actions:** one-click buttons for commands you run often, such as build or test
- **Schedules:** run a task at a set time
- Project instructions: Progravity reads `AGENTS.md`, skills, slash commands and memory files, so Gemini follows your project's rules. Skills you added to your Google account in Gemini apply too, and the reply says when one was used
- Add more tools through MCP servers on your PC
- **Hooks:** run your own scripts before or after Gemini's steps, or when it finishes
- **Local bridge:** let other programs and coding agents on your PC work through Progravity, with the `progravity-cli` command-line tool. It is off until you turn it on under **Settings › Connection**

### Long sessions

- **Models:** choose Gemini's model and how hard it thinks in the message box. Progravity starts with the best model your account has.
- **Long chats:** when a chat gets very long, Progravity continues it in a new Gemini conversation with a summary and Gemini's own notes. Gemini can still look up anything from earlier. Type `/compact` to do it yourself, with notes of your own. A ring in the message box shows how full the chat is.
- **Continue in a new chat:** start another chat from a summary of this one, which you can read and change first.
- **Several Google accounts:** switch with one click, or let Progravity switch when one account reaches its limit.
- **Tidy Gemini history:** each project's chats sit in their own Gemini notebook ("Progravity: " and the project's name), so they don't crowd your other Gemini chats. Delete a chat or remove a project in Progravity, and Gemini deletes it too. You can turn the notebooks off in **Settings › General**.
- **Usage meter:** see how much of your Gemini limit is used and when it resets.
- **Long builds and tests:** Gemini can leave one running and end its reply. When it is done, Gemini reads the result and goes on by itself. It can also watch a log or a dev server and act on an error as it appears. After five times without a word from you it waits. You can turn this off in **Settings › General**.
- **Queue and steer:** type your next message while Gemini works, or send a correction in the middle of a task. Move waiting messages up or down, also ahead of another chat's.
- **Tray and notifications:** close the window and Progravity keeps running. It tells you when Gemini finishes or needs you.
- Answers show formulas as real maths, and tables, lists and code as Gemini writes them
- Light and dark themes that follow Windows, text size, a sidebar and panel you can widen by dragging their edge, find in chat (Ctrl+F), search inside all your chats (in the sidebar, or with Ctrl+K), a command menu (Ctrl+K), and a list of keyboard shortcuts (Ctrl+/).
- Every part of the app works from the keyboard, and it follows Windows contrast themes.
- **Updates:** Progravity updates itself and checks each update's signature before it installs it.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/new-chat-dark.webp">
  <img src=".github/assets/new-chat-light.webp" width="900" alt="The new chat screen: What should Gemini work on?, the message box, suggestions and keyboard hints.">
</picture>

## Privacy

- **Your code stays on your PC.** Gemini sees only what it reads during a chat, as if you had pasted it into Gemini yourself.
- **Your Google sign-in stays in Progravity's Gemini window.** It is not written to logs and not sent anywhere else.
- **No account, no analytics, no tracking.** Progravity sends nothing about you. When it starts and once a day, it asks GitHub if there is an update. You can turn this off.
- **Gemini works only in the folders you add**, and a chat without a project only in its own folder inside `.progravity`. Its commands run with your normal Windows rights, which is why *Ask first* is the default.
- **One data folder.** Chats and settings are in `.progravity` in your user folder. To remove everything, uninstall from **Windows Settings › Apps** and tick **Delete the application data**.

The full list is in the app under **Settings › Privacy** and in the [privacy policy](https://maliktafheem.github.io/progravity/privacy/).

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
In <i>Ask first</i> mode it cannot change anything until you allow it. You can undo the file changes of any reply with one click. If you use Git, you can also review every change before you keep it.
</details>

<details>
<summary><b>Do I need to keep a browser open?</b></summary>
<br>
No. Gemini runs in a hidden window inside Progravity.
</details>

<details>
<summary><b>How do I update Progravity?</b></summary>
<br>
Inside the app. You don't need to uninstall anything. When a new version is out, an <b>Update</b> button appears at the top of the window (Progravity checks when it starts and once a day). Click it to open <b>Settings › About</b>, then choose <b>Restart to update</b>. Progravity checks the update's signature, installs it and restarts. Your chats, settings and Google sign-in stay. If Gemini is still working or messages are waiting in the queue, the update waits until they are done.

When you first upgrade from 1.0.12 or earlier, Progravity saves each chat in a separate file and relinks your Gemini connections in the background. Relinking can take a few minutes. The old <code>chats.json</code> stays on your PC for rollback. It can still contain chats you delete later. Version 1.0.12 sees the history as it was at the upgrade.
</details>

<details>
<summary><b>What happens when Google changes the Gemini website?</b></summary>
<br>
Parts of Progravity may stop working until an update fixes them. Progravity checks for updates when it starts and once a day, so a fix reaches you soon after it is released.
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
