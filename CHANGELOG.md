# Changelog

What changed for people who use Progravity. Each version's section is what `scripts/release.mjs` checks for before a release.

## 1.6.0

- **"I hit my tool-call limit" no longer happens after a short connection drop.** When Progravity's connection to Google dropped for a moment while Google read its tools, the message went out without them, and Gemini said it had run out of tool calls until Progravity was restarted. Now the message waits for the connection and has Google read the tools again.
- **When Google takes a message and never answers it,** Progravity notices after about 35 seconds instead of 90 and asks again, always from a freshly loaded page. This happened to about one message in twenty, always shortly after Google had read Progravity's tools.
- **A reply that is still thinking is left alone.** Progravity used to cut it after 90 seconds without a word and ask again. It now gets four minutes.
- **The first command after an update is no longer refused.** When Google asked for permission during a reply, which it does after an update or an account change, Progravity could take a real call for a repeated one. Gemini then said "tool error" and gave up on the step.
- **Every line Gemini writes stands before its own step.** After a permission from Google, the earlier lines of the reply disappeared and the rest stood above all steps, so it looked as if Gemini had talked first and worked later. Now each line keeps its place, here and in T3 Code.
- **The top of a chat names the app that works in it,** such as T3 Code.
- **After an account switch or on a slow connection,** a message waits until Google really has the tools, so Gemini no longer answers that they aren't connected.
- **When Gemini says its tools aren't connected,** Progravity asks again by itself, and that message tells Gemini that the tools work now.
- **In T3 Code, a finished task no longer shows its whole answer twice.** When Gemini answered before closing its plan, Progravity asked it to go on, and it wrote the full answer again. In another app it now adds only what is new.
- **Progravity's commands work in T3 Code and other apps.** Type `/` for `/usage`, `/compact`, `/btw`, `/goal`, `/style`, `/imagine`, `/video`, `/music`, `/deepresearch` and your saved commands, and `$` for your project's skills. `/usage` shows how much of Gemini's limit is gone and when it resets, without using any. Pictures, videos, music and research ask you first, every time.
- **T3 Code shows what Gemini is doing.** A step appears when it starts, with Gemini's thoughts beside it, the context ring moves while it works, and pictures show in the reply. You're told when the account changes, when little usage is left, and when a chat works in a copy of the folder.
- **Stop ends everything.** A program from the Microsoft Store, such as its PowerShell 7, went on after Stop and after its time limit. And when you pressed Stop in T3 Code right after writing to a working Gemini, T3 Code showed a stopped task while Gemini and its subagents went on. Now all of it stops, and what Gemini had not read yet goes along with your next message.
- **What you write in T3 Code no longer gets lost.** A message sent before Gemini began goes together with the one before it, pictures included. One sent while a stopped reply still ends waits for it. A question that was open when you wrote is asked again.
- **A chat that works in its own copy of the folder** can be used from T3 Code again.
- **Subagents in T3 Code.** You can write while they work. Stop ends them as well. Each one's row says what it does, why it waits or why it failed. If some did not finish, your next message asks whether they should.
- **No subagent is forgotten.** One whose Gemini page crashed is reported as failed and can go on. One that waits for a failed one no longer holds back the others' results.
- **Memory.** The newest notes always reach Gemini, also when your instructions are long. Settings opens long memory files too.
- **Skills and instructions made for other agents** are read as they are. Progravity refused about one skill in five because of how its header was written. Instructions of a folder are given again when a file changed or a conversation starts over.
- **MCP servers.** A server that answers with a lot of text, such as a browser tool, is no longer ended with all it had open: Gemini gets the answer cut, with a note. Gemini also reads the server's own reason when a call is refused. Servers started with `npx` work, and so do servers that only know the newest MCP version.
- **Pasting several lines into the terminal chat** is one message now.
- **Work goes on after a crash, an update or a restart of Windows.** A reply that was cut off goes on from its recorded steps, and so do subagents and the messages that waited. In T3 Code the same request stays open meanwhile. What you stopped, and everything open when you quit, still waits for you. Gemini is told which command was at work when the app closed, so it checks before it starts that one again.
- **Long commands no longer depend on the app.** A command in the background goes on when Gemini's page crashes, when Progravity crashes and during an update. Progravity finds it again at its next start, with its output and how it ended. When you quit, Progravity asks whether to stop it or leave it running.
- **Long commands end well.** Time in which the computer slept doesn't count. Gemini can give a command more time, and gets a word before the time is up. A command can bring a clean-up line that also runs after Stop, for example to release a graphics card. The chat shows the last line a command printed.
- **Gemini can look again by itself.** For something that takes a while, it sets the time of its next look, and the chat shows when and why. A command that says nothing for long gets a look too, three at most.
- **Before a long run,** the message box names what could cut it short: little usage left, standby, a mode that will ask you.
- **Work goes on while it gets somewhere.** The fixed number of automatic continuations is gone. Progravity stops after three replies in a row without a new step, and says so.
- **Long tasks need fewer messages.** Google ends a reply after eleven rounds of steps without telling Gemini. Progravity now tells it when two are left. Finished work ends in the same reply instead of a second one that repeated the whole answer, which saves usage. The limit never ends a task: Progravity goes on by itself until the plan is complete, and now also when Gemini wrote no plan.
- **Faster with several chats or subagents.** While two or more worked, every step waited 2.5 seconds to be sure which chat it belonged to. Measured on 100 steps, half a second is enough. An unclear step still waits, and is refused if it stays unclear.
- **Goals go on without the window,** also after a restart, and from T3 Code with `/goal`. Before a goal counts as met, a second look has to prove it.
- **Undo reaches what commands changed.** Progravity keeps the files of a Git project before a command runs. When you go back in a chat, you see which files return and which can't.
- **Long files in parts.** Gemini writes a long file in pieces, so a dropped connection costs one piece and not the file. An edit that doesn't fit names every place that missed, with the lines that differ.
- **One honest state for every chat.** The sidebar, the start page, the tray and other apps say the same: it works, it waits and for what, it needs you, or it failed. After a night the start page lists what happened in each chat.
- **One unclear message holds up only its own chat.** Before, all chats waited until you said whether it had arrived.
- **What you write or pick while an answer is on its way stays.** News of other chats that came in the same moment got lost before.
- **Safer approvals.** Three quote characters could hide a second command from the approval card and from your Deny rules. A Deny rule now also holds for every other tool that does the same. A permission card of another app in your Google account gets a no.
- **Copies and worktrees** are listed under Settings, Storage. One that couldn't be deleted goes at the next try.
- **An idle thread in T3 Code no longer ends Progravity.** When T3 Code had started Progravity, it also ended it, about ten minutes after that thread's last reply, with the commands of every chat. Windows now starts Progravity on its own.
- **Updates work while T3 Code is open.** This update refreshes the tools linked to Gemini once for each Google account, so its first message may take about a minute longer.
- **Subagents go on right after the reset,** also when the computer slept through it. They could wait up to half an hour longer.
- **A message sent when the usage is used up is no longer forgotten.** Progravity held it back until the reset, and then only told Gemini to go on. Now your words and your files go along.
- **A short report after long tasks.** When a task took more than half an hour, the last answer is followed by what happened: how it ended, commands that still fail, files changed, checks, subagents, and how long it waited and for what. It comes from Progravity's own records and costs no usage. T3 Code shows it too.
- **Answers while you are away.** A new switch in Settings, off at first: a question that gets no answer for ten minutes takes the choice Gemini recommends, and the work goes on. The question shows the time, and Gemini says in its answer what was decided that way. Permissions, plans and questions without a recommended choice always wait for you.

## 1.5.4

- **Writing in T3 Code while Gemini works now steers the reply,** as in Progravity's own window. T3 Code sends your words as a Stop followed by your message, and Progravity used to stop the reply and start a new one. Now the reply goes on, and your words reach Gemini with the result of its next step. When no step is left, they go out right after the reply, in the same turn in T3 Code. A message with files still starts a reply of its own.
- **An approval that was open when you wrote** is asked again in T3 Code, instead of being refused.
- **Stop in T3 Code** now waits about 2 seconds before it stops Gemini, since that is how Progravity tells a Stop from a steer.
- **Search** no longer misses a change when a chat changes twice within one millisecond.

## 1.5.3

- **Full access in T3 Code is full access.** An edit with a line Progravity blanks for other apps, such as a path or a name from your Google account, was sent to Progravity's window for approval, so T3 Code never saw it and Gemini waited. T3 Code now answers it by its own setting; the approval says some lines are blanked there. Gemini is also no longer told "ask first" when the other app decides, so it carries the work through as in Progravity.
- **Gemini at 100% usage stops and says so.** When an account's usage is used up, Gemini web still answers, but on a much lighter model, with short shallow replies. Progravity now holds the message instead, says so in Progravity and in the other app, and goes on by itself when the limit resets, or at once when you switch to an account with usage left.
- **The model you pick in another app is the one Progravity shows.** An open chat in Progravity's window shows the model and thinking level of its last message; a new chat shows the one you picked last. A command's end goes on with the chat's latest model, not the one from when the command started. T3 Code's model and thinking picker is used from the first message, and a chat whose saved model is gone opens anyway.
- **Stop and answers in other apps are more reliable.** Stop works also while a message is still being prepared, Stop after a steer ends the work from before it, and an answer to an approval, question or plan that does not arrive in Progravity now says so instead of being lost.

## 1.5.2

- **Writing in T3 Code during a long command no longer stops it.** T3 Code sends what you write while Gemini works as a Stop followed by your message, and Progravity ended every background command on that Stop, so asking "working?" could kill a training run. Now your message reaches Gemini with the command still running, and Gemini decides what to do.
- **Stop in another app still stops everything.** When no message follows within a few seconds, the background work ends too, as with Progravity's own Stop.
- **A waiting row in other apps.** While the app waits for a command Gemini left running, a row says which command it waits for, instead of showing it as finished.
- **Quitting or restarting the other app** no longer ends the commands it started. Their result comes with your next message there.

## 1.5.1

- **Long commands go on by themselves in T3 Code and other apps.** When Gemini leaves a command running, such as a training run, the other app now waits for it to end, and its end starts Gemini's next reply there, as in Progravity. Before, the app stopped waiting after ten minutes and the chat went silent until you wrote again.
- **Runs longer than an hour.** Gemini can say how long a background command will take, and it may then run half as long again, up to 24 hours. Before, every background command was stopped after an hour, which could end a script before it shut down a cloud GPU. The approval shows the limit. Stop, deleting the chat and quitting Progravity still end it.
- **Replies look right in T3 Code and other apps.** A table no longer shows a half-written row above it, a list no longer comes twice, and a reply that starts a long command no longer stops mid-sentence until the command ends.
- **Gemini's account skills.** When a reply used a skill from your Google account, other apps now show the note Progravity shows under it.
- **Commands in Windows PowerShell 5.1:** Gemini now passes code with quotes to programs such as Python in a way that keeps the quotes.
- **A connection that Cloudflare refuses for a while** is tried again by itself at the usual pace, as before 1.5.0, instead of waiting for Try again.
- **Updating** refreshes the tools linked to Gemini once, so the first message after the update may take about a minute longer.

## 1.5.0

- **Use Progravity in T3 Code, Zed, JetBrains IDEs and other apps.** Pick it there as your agent. You get Gemini's models and thinking levels, the modes, file changes with their differences, approvals, Gemini's questions and plans, pictures, Stop, and earlier chats. **Settings › Connection › Other apps on this computer** shows what to paste in each app.
- **You stay in the other app.** Approvals, questions, plans, new folders and usage limits show there. Progravity starts by itself in the tray when an app needs it.
- **The other app's mode decides what Gemini may do without asking.** In T3 Code's Full access, Gemini changes files and runs commands without asking you. What you deny under Permissions, and what Progravity always blocks, stays blocked. **Approve commands in Progravity** in Settings keeps commands waiting in Progravity.
- **Folders.** The first time you use a folder, the other app asks whether Gemini may work there. Git worktrees of a project open without a question.
- **A late yes counts.** When you approve after Gemini stopped waiting, the change is made and the same task goes on in the other app.
- **Fixed:** through `progravity-cli acp`, replies came out twice or in pieces, and an app that offers its own tools could not start a chat. `progravity-cli exec` printed only the first words of a formatted reply.
- **`progravity-cli.exe` comes with the installer**, next to Progravity, so the other apps above can start it without a separate download.
- **Zed and JetBrains IDEs** follow the same protocol as T3 Code, but have not been tried on Windows yet.
- **Less memory while you are not looking at Gemini.** Its hidden page closes after half a minute without use and opens again when needed.
- **Commands in Auto ask first more often where they could reach secrets or write files**: a bare wildcard such as `cat *`, a download into a file such as `curl -o`, or a program run for each file such as `rg --pre`.
- **Report a problem** now includes a short note of the last crash (the version and the place in the code, never paths or your text) and the latest connection events.
- **Fixes:** a draft could be overwritten when the tray menu or an approval window opened; the terminal panel could freeze or take the focus; with several chats at once, changes waiting for another chat now come back reliably, and copies are no longer made while a reply is stopping; removing Progravity with its data also removes the folders of its earlier name.

## 1.4.0

- **Several chats at once.** Write in another chat while one works: each message goes out at once, with no queue. With the stable address (Settings, Connection), up to 16 can work at the same time for each Google account. Beyond the first four, Progravity adds a connection the first time one is needed, which takes about half a minute once. Without the stable address, one chat works at a time, as before.
- **Chats share the project folder.** Two chats working on different files work side by side. When one would change a file that another chat is changing, it moves into its own copy without asking you, and its changes come back when the other chat is done. Your own edits are never overwritten.
- **Each chat keeps its own mode.** A chat in Plan and one in Full access run side by side.
- **Up to 15 subagents**, set in Settings. Your own messages always go first.
- **Stop in one chat** no longer holds back the messages waiting in your other chats.
- **A message Google leaves unanswered**, such as the summary after an account switch, is asked again in the conversation Google opened, on a freshly loaded page. Before, it went out again into a new conversation each time, and the chat stayed without an answer until a restart.
- **A short drop of the connection** no longer marks Gemini's tool calls as failed: Progravity waits for it to come back.
- **A hook that runs too long** no longer holds up the tool call behind it: Progravity stops waiting for it a few seconds after its time is up.
- **Updating** refreshes the tools linked to Gemini once, so the first message after the update may take about a minute longer.

## 1.3.4

- **Your chat stays where it is.** When Gemini does not answer a message or answers with an error, Progravity now tries again in the same Gemini conversation, up to five times over about 18 minutes. The chat shows when the next try comes, and Stop ends the wait. Before, it tried once and moved the chat to a new conversation with a summary.
- **No surprise summaries.** A chat whose last reply you had stopped could come back with a summary after Progravity was restarted. It now goes on in its own conversation.
- **Chats are shortened later.** By default a chat now stays in one Gemini conversation up to about 900K tokens instead of 400K. If you already use Progravity, your setting stays: change it under **Shorten a chat at** in Settings. Long chats count more toward your usage, and you can shorten one yourself at any time.
- **Your usage is used to the end.** Work that goes on by itself, such as an open plan or the result of a background command, stopped when 90% of the 5-hour limit was used. It now goes on until the limit is really reached. A reply that the limit cuts off goes on after the reset, unless you turned that off in Settings.
- **No more "say continue".** Gemini is now told not to ask you to say continue, because Progravity goes on with an open plan by itself.

## 1.3.3

- **No needless wait in busy chats.** In 1.3.2, a message could start about 12 seconds late every few minutes, and the next one could be slow too. Progravity asked Gemini to read the project tools again before Gemini was ready to. It now asks at the right moment.

## 1.3.2

- **Long chats keep working.** Replies in long sessions could start very late, stop halfway or lose access to your project. Four causes were found and fixed. Gemini now reads the project tools before your message instead of during the reply.
- **Stop really stops.** Stop, a lost connection, quitting and switching accounts now end the reply at Google as well. Before, it went on unseen, and its tool calls got in the way of your next message. After Stop the chat goes on in the same Gemini conversation and knows what was already done.
- **A reply that breaks off goes on by itself.** After some work was done, Progravity continues from the recorded steps, up to three times in a row. **Continue by itself** in Settings turns this off.
- **Fewer "I have no tools" answers.** Gemini could mix up the names of Progravity's tools and then believe for the rest of the chat that they were gone. Each message now holds the right name, and Progravity asks again if it still happens.
- **Open plans are finished.** A short reply that made progress on an open plan is followed up too.
- **Very long lines.** Gemini can read on inside a line longer than 256 KB, such as JSON in one line.
- **After updating**, Progravity refreshes the tools linked to Gemini once. The first connection may take a few minutes.

## 1.3.1

- **Reconnect after a network interruption.** Progravity keeps reading the same Gemini reply through temporary network failures. If the stable address is unreachable, the app shows the problem and retries automatically. Try again wakes all waiting connections.
- **Recover interrupted replies.** Progravity checks the matching saved answer, including after a file change or approval. New progress can keep a reply open. A saved partial answer prevents an automatic resend.
- **Resume long tasks.** Gemini gets clearer instructions to check completed work and running commands before continuing. An interrupted tool call no longer leaves the next message using an outdated conversation token.

## 1.3.0

- **Move, delete and undo.** Review file moves and deletions in the chat. Undo can restore text and binary files up to 16 MB. For a Windows rename that changes only the letter case, use an intermediate name.
- **Search and review.** Ctrl+K finds project files. Gemini can ask for matching paths or counts, and the Changes panel highlights edits within a line.
- **Terminal input.** Rapid keystrokes reach the shell in order. The terminal shows the cursor and supports more navigation keys.
- **After updating**, Progravity refreshes the tools linked to Gemini. The first connection may take longer.


- **One answer for a long task.** When Gemini runs out of steps in the middle of a task and goes on by itself, what it says in between folds away with its steps. Only the last reply shows as the answer, for subagents and for your own chats, and "Gemini finished" comes once, at the real end.
- **Gemini's suggestions are buttons.** Next steps that Gemini offers at the end of a reply showed as raw tags. They are now buttons under the last reply. A click puts the suggestion in the message box, so you read it before it goes out. Chats you already have show them right too.
- **Subagents can look at pictures.** While several subagents worked, looking at an image, a PDF or a screenshot failed with "All extra Gemini pages are busy". Looks no longer need a page: a few run at once, and the others wait their turn. A look no longer keeps a subagent from starting either.
- **Usage moves while Gemini works.** The usage figures now follow a long reply and its subagents, about every half minute, not only after a reply.
- **New versions show within minutes.** Progravity looks for a new version every 15 minutes while it runs, and when you come back to its window. It tells you once, with a Windows notification when you are in another app.
- **Your tests run by themselves.** Pick one action per project under **Settings › Actions › Check after edits**, such as its tests or a type check. Progravity runs it after each reply that changed files and shows the result under the reply. When it fails, Gemini gets the output and goes on to fix it, up to three times. When the action or a file it reads changes, it asks for your OK again.
- **Gemini can look in your other chats.** Write "do it like the login fix last week", and Gemini finds that chat and reads it. It only sees chats of the same project. **Settings › General › Look in other chats** turns it off.
- **Gemini knows what you changed.** Edit a file that Gemini has read, take its edits back with Undo, or change AGENTS.md, a rule or a memory note: your next message tells Gemini, once. A line above the reply says what it was told. Before, Gemini went on from the old text until it read the file again, and changed instructions reached new chats only.
- **"Remember this?"** When you correct Gemini, it can offer a note for later chats under its reply, with **Keep** and **No**. Nothing is saved until you press Keep, and a note you refused does not come back. **Settings › General › Offer notes to remember** turns it off.
- **Change a plan before you approve it.** Press **Edit steps** on a plan to change a step's words, cross one out or add a note. Gemini follows your version.
- **Long pastes fold.** A long paste shows as one line in the message box, such as "Pasted text 1, 42 lines", and goes out in full. You can read it, unfold it or remove it.
- **Fix all.** A review with more than one finding has one button for all of them.
- **Comments on any line.** In an open file, press **+** beside a line to tell Gemini what to do there. Before, only changed lines took comments.
- **Older messages with the arrow keys.** Up in the message box goes on to older messages, and Down comes back.
- **Ask from anywhere.** Press **Alt+Shift+Space** in any program and a small message box opens over it. Write, choose a project and press Enter: it starts a new chat, and a notification tells you when Gemini is done. **Settings › General** changes the shortcut or turns it off. The tray menu has it too.
- **Silent replies end sooner.** When Gemini takes a message and never starts to answer, Progravity asks again after two and a half minutes instead of four. It now does so for messages with files, for messages that waited in the queue or went on by themselves, and while subagents work.
- **Type errors at once.** Switch on **Settings › Actions › Type errors after edits** for a project with TypeScript, Python, Rust, Go or C++. After each edit Gemini hears which type errors the edit brought, also in other files it changed, and fixes them in the same reply. The step shows them too. It uses the language servers your editor uses, which close again after ten minutes without an edit.
- **Pictures arrive once.** Gemini can ask for a picture or PDF with your next message. It no longer gets the same unchanged file twice in one conversation, and after three such messages in a row it waits for a word from you, so it cannot use up your limit by itself.
- **One change across several files.** Gemini can now edit and create up to 20 files in one step. If an edit does not match, nothing is written. If a write fails, Progravity tries to restore earlier changes and flags any files that need review. In **Ask first** you see every file on one card and answer once. Undo takes all of it back.
- **Work in more than one folder.** A folder you add beside a project was always read only. Click **Read only** beside it under **Files › Other folders** in the panel to let Gemini change files and run commands there too. It asks as it does in the project, and Undo covers those files.
- **Your own commands run while Gemini works.** Type `!` and a command, and it runs at once beside the reply. Its output goes with your next message, also with one you send into the running reply, unless you leave it out. What the command changes in a file is kept: Gemini's next edit goes onto it, and Undo asks before it takes both back.
- **Gemini can go on editing after a formatter.** When a command changed a file between two edits of one reply, every later edit to that file was refused. That's fixed.
- **Your PC stays awake for a long command.** When Gemini has answered but a build, a test or a pull request's checks still run, Windows does not go to sleep until they end. You can set a limit or turn it off: **Settings › General › Also after a reply**.
- **Many steps in one.** Gemini can write a short script that calls its tools: find every place, change each one, run the tests. A reply of Gemini's has room for about ten rounds of calls, and a script takes only one, so long tasks get further in one reply. Each call in it asks, shows and can be undone like any other. The row **Ran a script** opens to the calls, the script and its result.
- **Search finds more and takes less memory.** Ctrl+K also finds a chat whose messages have your words between them, and a chat by its pull request: type #18 or paste the address. The words it keeps while you search take at most 48 MB, however long your history is, and the results come faster.
- **A subagent's pull requests on its card.** When a subagent opens or changes one, its row shows the number and whether its checks pass, fail or still run, or that it is merged. Click it to open it on GitHub. The main chat hears of them with the subagent's result.
- **Write to a subagent.** Open one in the panel and write to it. A working one reads your message with its next step. One that is done, failed or stopped goes on with it and knows all it did before. You can take back what it has not read yet. The main chat hears of the new result and of what you wrote.
- **Subagents no longer get in each other's way.** When several change files at the same time, each works in its own copy of the project, with your uncommitted changes in it. Its changes come into the project when it is done, and Undo takes them back as before. What you changed meanwhile stays: where both of you changed the same lines, the subagent settles that in its copy first. If one is stopped, its changes wait in its copy until you bring them back or delete it. This needs Git 2.40 or newer in the project. **Settings › General › Own copies for subagents** turns it off.
- **Side questions.** Type **/btw** and a question, also while Gemini works. A card on the message box shows the answer; the chat and Gemini's work go on as if you had not asked. Gemini answers from the whole chat so far, the steps it is doing now included, and cannot read or change files for it. Page through your earlier side questions, or put an answer in the message box to use it. They are gone when you close the app.
- **Answer styles.** Choose how Gemini answers in a chat, under **+** in the message box or with **/style**: **Short** gives the result first and no more than you need, **Explaining** says why it chose what it chose, **Teaching** leaves you a small part to write yourself and looks at it afterwards. Write your own under **Settings › Instructions**. It counts from the next message on, and new chats start with the one you picked last on the start page.
- **Hooks at more moments.** Your own scripts can now also run when a chat starts, before your message goes out, after a step that failed, when a subagent starts or is done, and when the app tells you something, for example to send it to your phone. One before a message can keep it on your computer. One at the end of a reply can now send Gemini back to work: end it with exit code 2 and say what is missing. After three times in a row it is your turn. **Settings › Instructions › Hooks** lists all nine, and names a misspelled one.
- **Three more ready-made commands.** **/verify** has Gemini start your program and use it to see that the change works. **/security-review** looks for security problems in your changes. **/simplify** makes them simpler and keeps what they do. The findings of **/review** and **/security-review** now have a Fix button each, like **Review my changes**. Write what matters to you after the command, if you want.
- **Less of your limit used.** When several messages wait in a chat, **Send as one** puts them together, and one reply answers them all. A goal that must pass a check no longer spends a reply on it: Progravity runs the check itself when Gemini says it is done, and Gemini gets the output if it fails. A reply that only quotes an error text from a file is no longer asked again.
- **The answer in the notification.** Switch on **Settings › General › Show how the answer starts** to read the first words of a reply in the Windows notification.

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
