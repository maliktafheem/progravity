# Changelog

What changed for people who use Progravity. Each version's section is what `scripts/release.mjs` checks for before a release.

## 1.2.1

- **Long tasks finish.** Gemini ends a reply after about eleven rounds of tool use, even in the middle of a task. Subagents now go on by themselves until every step of their plan is done, and so does a chat whose reply ran out with its plan open. At the usage limit a subagent waits and goes on after the reset, or as soon as you take another account.
- **Honest results.** A subagent's report now comes with what Progravity recorded: how many steps ran and which files changed. One that gets no further says how much of its plan is open.
- **Linking to Gemini** no longer hangs on a click that Gemini's page ignored, which showed after an update as a wait and a second try.
- **Easier to read.** The sidebar has clear parts for Projects and Chats. What's new in **Settings › About** shows headings, lists and links.

## 1.2.0

- **A new interface.** The whole window is redesigned to be calm and easy to read, in light and dark. Blue marks what needs you, orange marks Gemini at work, green marks what was checked. The panel opens when it has something to show. **Search** (Ctrl+K) finds chats, messages, settings and actions in one place.
- **What each reply left behind.** Under a reply you see the files it changed, whether a check ran after the last edit and how it ended, and which commands Undo does not take back. It comes from what Progravity recorded, not from what Gemini says.
- **Undo is remembered.** Edits you undo no longer count as changes in the chat or the panel, also after a restart. **Put back** makes them count again, and an export keeps them.
- **Project main chat.** Click the project name to open its main chat or choose an existing chat from its menu. A project goal gives Gemini context. The main chat can delegate substantial work. For a large job, review the proposed workers and press **Start**. Other chats use subagents when you ask.
- **Parallel work.** Follow named workers, pause them after their current step, and resume with **Continue**. A worker can wait for another’s result. Workers stay with their parent chat, and related results can arrive in one follow-up.
- **Approvals.** Eligible requests stay available after Gemini’s call ends. If you allow an older write, Progravity checks the original file version again. A new read cannot authorize an outdated replacement. Commands and other tool calls can include a short explanation.
- **Usage recovery.** Eligible interrupted replies and workers can continue after Gemini’s limit resets while the app is open. After three consecutive resumptions, Progravity waits for you. You can turn this off in **Settings › Accounts and usage**, also for the ones that wait already.
- **File previews.** Open reports, spreadsheets, images and PDFs from the reply, including files produced by scripts. Fixed a Windows shutdown crash after rendering a PDF on a tested AMD system.
- **GitHub pull requests.** With GitHub CLI signed in, open a pull request, read checks and reply to comments. **Fix with Gemini** can use a failed check log or comment. Automatic fixes never run in Full access. The panel checks the branch, commit and destination again before each push. Review and push fixes yourself.
- **First replies and updates.** On a recognized first-reply error before any tool call or upload, Progravity can refresh its idle Gemini connection for the existing retry. **Try again** keeps your original request. When Gemini says the project tools are not registered, Progravity asks again by itself. Update errors distinguish a slow check from a stalled download.
- **Connection refresh.** Changed tool arguments trigger a one-time refresh of linked entries. You can start chatting once the first entry is ready while the others connect.
- **Nothing before the privacy notice.** On a new installation the first update check waits until you continue.

## 1.1.0

### Work you can leave alone

- **Background commands.** Gemini can start a long build or test, end its reply, and go on by itself when the command ends. It can also watch a log or a dev server and act when a line you or it named appears. Settings › General › Background work turns this off.
- **Write while subagents work.** A message in a chat goes out at once beside its subagents. When it has to wait, the app says why.
- **Interrupted replies.** Progravity retries a failed save and keeps partial text as it arrives. After Stop, Continue can start a fresh Gemini conversation with the saved steps. Quitting asks once while something runs.
- **Silent replies.** When Gemini acknowledges a request but returns no answer, Progravity checks for a saved reply. For eligible turns it can continue once automatically. This uses another request. Stop, uncertain delivery and completed file edits prevent automatic resending.
- **The usage limit.** You can continue on another linked account when Gemini refuses a request at the limit. Queued subagents wait for the reset. A worker that has already taken a step may still stop at the limit.
- **Schedules catch up.** An interval that came due while the app was closed runs once at the next start.
- **See what Gemini is thinking.** One quiet line under a running reply.

### Your chats

- **Search inside every chat** from the sidebar and Ctrl+K. A result opens the chat at that message.
- **Deleted chats stay 30 days.** Undo follows each deletion, and Settings › Storage lists them with Restore. In Gemini they are deleted at once.
- **Export chats** and import them on another computer. The file is unencrypted. It omits sign-in data and local image previews. Progravity checks that the backup fits the import limits before saving it.
- **The 300-chat limit is gone.** Saving one chat no longer rewrites every other chat. A damaged chat file can be isolated at startup. The first launch keeps the old `chats.json` for rollback. It may contain chats you delete later. Version 1.0.12 sees only the history as it stood at migration.

### Modes and approvals

- **Each chat keeps its own mode.** Changing one no longer changes the others. New chats never start in Auto or Full access by themselves. A stricter mode also applies at once to subagents, waiting messages, goals and background work.
- **Auto asks once per project before a program it does not know**, and each time before a command publishes, deploys, changes the system, overwrites or deletes files or things online, or touches keys and cloud logins.
- **Gemini asks before saving a memory note that every project reads**, except in Full access.
- An approval shows everything it allows, and a subagent's approval shows in its parent chat also after the reply ended.

### Projects, Git and files

- Commit waits up to ten minutes for its hooks and has Stop. The Git panel stays fast with thousands of new files, and says why when Git cannot be read.
- Large files can be read, searched and edited. UTF-16 files, line endings and accents survive an edit. Gemini sees the first and last lines of long output and can read the rest.
- Settings never saves an instruction or memory file over a change it has not seen.
- More text files can be attached, large uploads go on after a short network loss, and new programs are found without a restart.

### The window

- Text you typed is kept: half-written answers, plan feedback, comments, a commit message, a new chat's next message.
- Long replies with many steps and long chat lists draw faster, and a long answer shows from its first line.
- Words in angle brackets no longer disappear from replies, and web addresses are links.
- Errors are in plain words and name the button that helps.
- Many fixes for narrow windows, large text, the keyboard and screen readers.

After this update every connection to Gemini links once more, which can take a few minutes in the background.

## 1.0.12

### Parallel work and long chats

- Progravity prepares worker connections in the background after sign-in. The main chat can select a different available model and thinking level for each worker. The sidebar distinguishes finished, failed and stopped work.
- Long chats carry worker outcomes into the next conversation. Larger pasted handoffs fit in the queue. When Gemini overlooks recorded tool results, Progravity can give them back without rerunning completed work.
- Progress notes stay inside the activity list. The composer shows when Gemini is working or reconnecting. A short network interruption can resume the same reply without resending your message. A stalled reply keeps the text received so far. A send error clears when you switch chats or try again.

### Everyday improvements

- Gemini gets clearer guidance on checking assumptions, reporting results, and grouping related edits. Named workers see their tool restrictions.
- A finished media preview can be saved in the same reply. Collecting a pending generation uses the original approval.
- Notebook sync recognizes an empty account. Notebook errors no longer hold up unrelated chat deletions.
- Closing the temporary Google setup page can release its memory while chat stays open.

The first setup of worker connections can take a few minutes. Once linked, Progravity reuses them on the same account.

## 1.0.11

- **Slow answers are no longer cut off.** Gemini sometimes takes more than a minute to start a reply, especially on big tasks. Before, Progravity gave up after 60 s with "Gemini sent no reply content within 60 s", even though Gemini was still working, and later messages could fail the same way. Now a slow start gets the same time as any pause in a reply.
- **Attached files reach Gemini.** Text, code, PDF, Word, Excel, PowerPoint and other files now work. Before, every file was sent as if it were a picture, so Gemini went quiet or answered "I encountered an error". Pictures were not affected.
- **Start-up in the right order.** The launch screen now connects to Cloudflare first, then signs in to Gemini, and only then connects the project tools. Before, the project tools could fail while sign-in was still going, and your first message in a project could fail with them.
- **Retry shows what it does.** Pressing Retry on the launch screen shows that it is retrying, and if it fails again, it says so.
- **Plans finish properly.** Before its final answer, Gemini now ticks off the plan steps it finished and says which steps are left and why, so a plan no longer stops at "2 of 4" without a word.
- **Project tools stay connected.** After a Cloudflare drop, the connection tells Gemini again that it is back. If a tool sign-in expires in the middle of a request, it is renewed. With your own stable address the link is checked the same way.
- **Update check on slow networks.** Settings › About now waits up to 45 s for the update server instead of 15 s, which a slow connection can need, before it says "Could not check for updates".
- Code that Gemini ran shows its language, such as "python", as its label, instead of a long tag.
- A finished reply no longer waits on a stalled Gemini page, and usage and model reads after a reply stay with the account that ran it.
- The app's log (`hollow.log`) now records how the connection and the project tools did in each reply, as counts and codes only, never your messages or files.

## 1.0.10

- **Maths shows as maths.** Formulas Gemini writes now appear as real formulas, with fractions, symbols, subscripts and aligned equations, instead of raw code like `\frac{2}{0.27}` in grey boxes. A number between dollar signs, such as $4$, no longer shows its dollar signs. Point at a formula to see its LaTeX.
- **Tables read properly.** Bold, italics, code, formulas and line breaks inside a table now show as formatting, not as `**`, `*` and `<br>`. Columns no longer break a word in two, numbers line up, and a wide table scrolls inside its frame.
- **Lists keep their numbers.** A numbered list that Gemini interrupts with a formula or a note goes on at 2, 3 and so on, instead of starting again at 1. Code and formulas inside a list item stay inside it.
- **Everything else Gemini writes.** Struck-through text, task lists with ticked boxes, quotes of several paragraphs, line breaks, and escaped characters like `\*` now show as on Gemini's own page.
- **Easier to read.** Answers use slightly larger text with more space between lines, headings and sections, and quieter code names. What Gemini writes between its steps now looks like the steps, smaller and quieter, so the final answer stands apart.
- Replies you already have get the same maths, tables and list numbers when you open them.
- **Deep research shows its plan first.** After `/deepresearch`, Gemini's research plan appears as a card under the reply, with its steps and how long it expects to take. Type a change in plain words, such as "also cover Linux, skip pricing", and Gemini rewrites the plan; then press Start research. This one card replaces the confirmation before sending, and in Ask first it is the only approval. The plan waits as long as you like, even after a restart, and a notification tells you when it is ready.
- **Deep research knows the chat.** Gemini now writes what the chat already knows into the research question and can hand it project files to read as sources; the card shows what the research was told. When the report is in, your next message tells Gemini where it is, so you can ask about it straight away. A running research has Stop on its card, and a finished one has Open report.
- **Resize the sidebar and the panel.** Drag the edge of the left sidebar or the right panel to make it wider or narrower; the cursor turns into a left-right arrow there. Double-click the edge to put the default width back. The width stays after a restart, and the chat in between never gets narrower than it needs to be readable. With the keyboard, focus the edge with Tab and use the arrow keys.
- **Attach files to /imagine, /video, /music and /deepresearch.** Files in the message box now go along, such as a picture to make a logo like, or a paper to research. Before, they were left out.
- **Chats without a project, more robust.** Their files are never removed to make room when you have many chats, and moving or copying a chat refuses linked files instead of copying them. The terminal, Git, checks and Goal mode now work in the chat's own folder. Before, some of them used the shared Chats folder.
- **Gemini notebooks, safer.** Progravity deletes only notebooks it made itself, and never one that still holds a chat, for example one you moved there on Gemini's page.
- **Deep research, steadier.** A report is saved only into the chat's current folder: if you moved the chat meanwhile, the card says so and the report stays in Gemini. Stopping a research deletes its Gemini chat in the account it ran on, even if you switched accounts. After a restart the time limit counts from the real start, and Gemini hears about a finished report even if the first message telling it failed to send.
- Gemini starts a deep research only when you ask for one, as with images, videos and music, because each uses the account's small Deep Research allowance.
- Copy reply keeps the links in its Sources list working, even when a title has brackets or an address has spaces.
- A second goal in the same chat now runs as a goal. Before, its first turn went out, but its turns were not counted or checked.
- After a restart, Resume on a chat that stopped also sends the messages waiting for it in the queue. Before, they stayed paused until you pressed the queue's own Resume.
- When a message cannot reach Gemini, for example with the internet off, the reply says the connection dropped and offers Try again, instead of an internal error.
- When a rewind cannot go ahead because a file changed after Gemini edited it, the reason now shows above the buttons, in plain words, and says nothing was rewound.
- Smaller wording fixes: the terminal button in a chat without a project, and worktree folder paths in the handoff dialog.
- Very long or deeply nested replies and formulas can no longer slow the app down; such a reply shows as plain text.

## 1.0.9

- **Sources under web answers.** When Gemini answers from Google Search, the pages it used now show under the answer as a numbered list, and a small number after each sentence shows which page it came from. Point at a number to see the site, the page title and the line Gemini took from it; click to open the page in your browser. Copy reply includes the numbers and the links.
- **"Searched the web".** Above such an answer, a line says how many times Gemini searched and how many pages it found. Open it to see them all.
- **Gemini reads PDFs on the web.** Give Gemini a link to a PDF, such as a paper or a manual, and it reads the whole PDF itself and answers your question about it.
- **Faster, safer web pages.** A page Gemini reads is kept for 15 minutes, so reading the next part of a long page does not download it again. Pages that offer Markdown send it. When a link moves to another website, Gemini asks you again before it opens the new site. A page that shows nothing without JavaScript now says so, instead of looking empty.
- Going back to an older Progravity and then updating again no longer shows Chats twice in the sidebar.

## 1.0.8

- **Music.** Ask for a track, or type `/music` and a description, and Gemini makes one with its music tool (Lyria). It plays under the reply, and it is saved as an MP3 in your project when the work needs it, such as `assets/theme.mp3`. Undo and Put back cover the file, as they do for images and videos.
- **Deep research.** Ask Gemini to research something in depth, or type `/deepresearch` and your question. Gemini's Deep research reads the web for 5 to 60 minutes on Google's side, and you can keep working meanwhile. Progravity saves the report with its numbered sources as a new Markdown file in your project, such as `docs/research/toml-crates.md`, and notifies you when it is in. The step shows how far it has got. Undo covers the file. If you close Progravity during a research, it picks the research up again at the next start.
- **Chats without a project.** Not every question needs a folder. Under Projects, **Chats** holds chats of their own: press its new-chat button (or pick "New chat without a project" in Ctrl+K) and ask anything. Each such chat keeps the files it makes (an image, a report, a script) in a folder of its own, deleted with the chat, so every tool still works. When the work grows, use **Move to project** on the chat: its files go with it into the project, and nothing is replaced there. A chat in a project can still move to another project.
- **Tidier Gemini history.** Progravity now keeps its chats in Gemini notebooks: each project gets its own (named "Progravity: " and the project), and chats without a project share "Progravity: Chats". Your existing Progravity chats move there at once, new ones after their first reply, and a chat moved to another project follows. Answers, models and usage stay the same: Progravity never sends a notebook's instructions, sources or memory with a message. Gemini notebooks also appear in NotebookLM. Deleting one of these notebooks in Gemini also deletes its chats there. Turn it off in Settings › General › Gemini history; chats already moved stay where they are. Work, school and under-18 Google accounts have no notebooks and keep the normal history.
- **Deleting cleans up Gemini too.** When you delete a chat in Progravity, its Gemini conversations are deleted as well, and removing a project also deletes its Gemini notebook with the chats in it. Your project folder and your other Gemini chats are never touched. With several Google accounts, each account does its part the next time it is the active one, so a chat that continued in another account at a limit leaves nothing behind.
- When you type `/imagine`, `/video`, `/music` or `/deepresearch`, your message in the chat now shows what you typed, not the longer instruction Progravity sends Gemini. Edit and Copy use what you typed too.
- **Gemini's own skills.** Skills you add to your Google account in Gemini (Customize › Skills) also apply in Progravity chats when Gemini thinks they fit. A coding-style skill, for example, changes the code Gemini writes. Progravity now notes under a reply when Gemini used one, so you know where the style came from. You can turn a skill off in Gemini.
- The open chat you move to another project now shows that project at once. Before, its header, panel and files kept showing the old project until you opened the chat again.

## 1.0.7

- Progravity can connect to Gemini again on a first setup, after an update that adds tools, and for subagents' extra pages. Google rebuilt Gemini's Connectors page in December 2026 (new card menus, a new "Additional settings" section, a new save dialog, and no second app with the same address), and Progravity's automatic setup waited there for ever.
- The model menu follows Gemini's own list. When Gemini adds, renames or removes a model, such as the new Helium, Progravity shows it in Gemini's order by itself, strongest first.
- A message you send before Gemini is ready goes out only if you have not changed it or switched chats meanwhile; otherwise Progravity tells you and you send it again. Before, the edited text or another chat's draft could go out instead.
- Switching chats right after sending no longer leaves the chat you opened empty.
- An image Gemini makes from your reference pictures is never mixed up with an earlier request that used other pictures, and an image or video Progravity could not keep is reported as failed instead of as shown.
- Images and videos you give Gemini to look at are sent in pieces from disk with their real file type, and Stop works while they upload.
- If the connection to Gemini drops partway through a long reply, the reply picks up from the right place.
- A phone photo Gemini looks at shows upright in its preview, following the photo's rotation tag.

## 1.0.6

- A question or a step Gemini asks you about is always shown to you. If Gemini named the tool differently on its card, Progravity could answer the card by itself, and Gemini then said the question went unanswered.

## 1.0.5

- Gemini can make an image in the middle of its work, for example a logo for the project it is building, and carry on in the same turn. Ask for it in your own words or with /imagine. If the project needs the image, Gemini saves it as a new file, such as `assets/logo.png`, and never overwrites an existing one (a taken name becomes `logo-2.png`). It can also edit project images you name, for example "add sunglasses to banana.png". Saving follows your mode, like any other new file. Gemini makes images and videos only when you ask for one.
- /imagine works while Gemini is busy: after you confirm, it waits in the queue and runs next. Before, it only worked in an idle chat, and the image stayed in the chat where Gemini's tools could not use it.
- Gemini can save an image from an earlier reply into the project, so a follow-up such as "now give it a red tint" works on a real file.
- /video works. Before, Gemini answered that it had no video tool. Gemini now makes a 10-second video with sound (Veo, the video maker in Gemini's own app) in the middle of its work, landscape or portrait, for example a short demo clip for the project it is building, and carries on. It plays in the reply; if the project needs it, it is saved as a new MP4 file, such as `assets/intro.mp4`. It takes about a minute, counts toward your Gemini video allowance, and uses much more of the usage meter than a normal message.
- When Gemini sent a tool's approval to another of Progravity's connections, Progravity refused it and Gemini gave up with "Ok, I left everything the same.". The call is now sent on, refused there without running anything, and Gemini calls again through the right connection.
- After an update that adds tools, Progravity links Gemini's custom app again once when it starts (about a minute), so Gemini can use the new tools.
- Gemini's instructions now say exactly what each mode lets it do. In Plan mode, Gemini can still make an image or video you ask for, to show in the chat (it is not saved); before, its instructions said Plan was for reading only. Tools from your own MCP servers ask first in every mode except Full access, and Gemini now knows it.
- A chat is no longer named after Progravity's own instructions, such as "@Progravity (For ask_user, step_for_you…", when Gemini gives it no name.
- Saved images show in Changed and in the Undo card. Undo and Put back now cover new files up to 16 MB, images and videos alike; before, a new file over 2 MB stayed when you pressed Undo.
- A scheduled run that can no longer go, because its schedule was edited to be paused or to use a lower permission, or was paused or deleted just as the run's turn came, is removed from the queue, and the other queued messages go on. Before, the run was refused when its turn came and every chat's queue paused.
- Deleting a chat or a project, or rewinding a conversation, while messages wait in its queue now cancels their scheduled runs at once.
- Deleting a worktree chat also deletes its check results.
- If saving a project action fails, its check history stays as it was. Before, the history could change while the action did not.

## 1.0.4

- While Gemini works, the lines it writes between its steps go into the Working section with the steps as each step starts, and only the answer shows below. Before, every line showed below the section until the reply ended.
- When Gemini wrongly answers that Progravity's tools are not available, for example "test.txt was not created because the local Progravity file and command tools are not available in this turn", Progravity now recognises it and sends the message again, as it already did for other wordings. Before, a file name in the sentence or the words "file and command tools" hid it.
- Full access takes screenshots without asking, as it does everything else. Every other mode still asks before each screenshot.
- Each mode in the mode menu has an ⓘ that shows its full description. The description box under the list is gone: it changed height from mode to mode, so the modes moved under the pointer.

## 1.0.3

- When Progravity closes while Gemini is working, for example while a command of Gemini's runs, the chat comes back listed under "A chat stopped when the app closed" with Resume and Keep paused. Before, it came back as "Delivery uncertain", although Gemini had clearly received the message, and every queued message waited until you settled it.
- Turning the local bridge off, or taking away its Full access, removes its waiting messages instead of pausing the whole queue, and the waiting `progravity-cli` command ends at once with "The queued turn was removed before it started." The same happens when you remove a waiting `progravity-cli` message from the queue yourself; before, the command waited until it timed out.
- Pausing or deleting a schedule removes its run that was still waiting in the queue. Before, that run stayed, was refused when its turn came, and paused every other queued message with a hard-to-read note.
- The card for listing MCP tools says it may start your local MCP servers ("Allow Gemini to start your local MCP servers and list their tools?") instead of "use a tool".
- Settings, Instructions shows a project's hooks.json and mcp.json paths without the `\\?\` prefix Windows adds to some paths.
- A chat's title no longer starts with an internal code such as "HR2mVKMUcDhm-1" when Gemini names the chat after one.
- While Progravity starts without a connection, the model button says "Model High" instead of "High High" until Gemini's model list arrives.
- Checking for updates works on networks that cannot reach one of GitHub's download addresses. Progravity used to wait on that address until the check gave up with "Could not reach the update server"; now it moves on to the next address after two seconds.
- Good news, such as "Progravity updated to 1.0.2", shows in plain text with a check instead of in the red used for problems.
- A step that did not run because you pressed Stop is shown in plain grey and no longer counted as failed.

## 1.0.2

- First-time setup now goes in three steps: the privacy notice, then the stable address on your Cloudflare account (or Skip), then Google sign-in. Progravity opens only once Gemini is fully ready, and nothing reaches Gemini or the internet before you have read the notice. Gemini's custom app is linked once, at the address it keeps.
- The stable address step says plainly what it gives (ready in about a second, several chats at once) next to what you get without it, with shorter steps.
- Setting up the stable address later, in Settings, restarts Progravity by itself and keeps it on its start screen until Gemini is linked at the new address.
- Large attachments, such as a long video or a big PDF, go to Gemini in 4 MB pieces read from your disk one at a time, so even a large video takes little memory while it uploads. A line shows how far the upload has come, and Stop works during it.
- Sending a large attachment no longer freezes Progravity. The upload was held up inside Progravity, and every other part of the app waited behind it.
- Videos, audio, Word and Excel files, spreadsheets and code files reach Gemini with their file type, so Gemini can open them. An attached video used to reach Gemini as a file it could not open.
- When your internet connection drops during a reply, the reply says so in plain words ("The connection to Gemini dropped…") instead of showing a code such as `fetch_failed`.
- Undo's results show paths with `/` like the rest of the app, a restored file says "Restored to how it was before this reply" instead of the button's words "Put back", and a file brought back with Put back says so.
- A finished reply shows its answer on its own. The short lines Gemini writes between its steps ("Starting both subagents…", "Waiting for…") move into the folded work list, next to the steps they describe, instead of standing above the answer.
- Gemini's replies say what was done in everyday words instead of naming tools or internal names such as `agent-2` (system prompt v10).
- A reply no longer ends with Gemini's raw suggestion tag (`<FollowUp label="…"/>`); suggested follow-up questions are left out.
- A line that starts with a number after a step ("…under `assignment/`.6 Python files") is no longer glued to the line before it.
- When Gemini answers a reply on a lighter model than the one you picked (it does this now and then, for example for a one-word answer), your next messages no longer fail with "Model … is not available on this account" until a restart. Which models you can use comes only from Gemini's own model list.
- If Gemini changes its page and Progravity can no longer read a reply, the reply says so and that an update may be needed, instead of ending empty. A reply that stops partway says it stopped partway, and keeps the part that came.
- You can move a queued message up or down the queue, also ahead of messages queued in other chats, and while messages wait for Gemini's usage limit to reset.
- When Gemini writes a file into folders that do not exist yet, each new folder is checked to be inside your project before the next one is made.
- The sign-in screen no longer shows two full stops after its first sentence.
- Looking at an image, a PDF or a screenshot always uses Gemini's quickest model. A look that takes longer than one tool call allows keeps going, and Gemini picks up the answer on its next call instead of the look failing. The "Model for looks" setting is gone.
- The terminal shows what you type once. PowerShell redraws the line on every key, and each redraw used to be added after the last.
- A reply you stopped says "Stopped after", with a plain note instead of a red error that said the call was not run.
- The plan in the side panel no longer looks active when it belongs to an earlier reply. Once a reply ends its plan says Done, or that the reply finished before every step was ticked off, and Gemini is asked to tick off its last steps.
- When a long chat moves to a fresh Gemini conversation, a message you send while Gemini writes its notes now waits for them instead of cutting them off and wasting the prompt. Skip still sends at once. The divider says the chat passed your Long chats setting, instead of saying it filled the conversation.
- "Nothing new from Gemini" no longer counts the time Gemini waited for your answer or for a command to finish.
- Plan cards show quotation marks instead of `\"`, Keep planning brings its feedback box into view, and code in a reply keeps its frame when it wraps onto a second line.
- Messages from the app speak to you directly: "You denied this call" instead of "The user denied this call", without the instructions meant for Gemini.
- When Gemini wrongly says it cannot use your folder or Progravity's tools, Progravity recognises more of the ways it says so, and asks again.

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
