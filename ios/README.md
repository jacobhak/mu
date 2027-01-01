# mu for iPhone and iPad

This UIKit client (iOS and iPadOS 26+) connects directly to each SSH host. Save a separate connection for each machine, even if another host lists its sessions.

## Try it without a mu account

On an Apple Silicon Mac, open an iPhone or iPad in Xcode's Simulator (iOS 26+). Unzip `mu-simulator.zip`, drag `MuSpike.app` onto the simulated home screen and open **mu**. Tap **Explore sample workspace**. You don't need Rust, an SSH host or a model account to run the packaged app.

On a physical iPhone or iPad, [sideload the release IPA](#run-on-a-device), open **mu**, and tap **Explore sample workspace** on **Connect**. Release and Debug builds include the same sample workspace.

1. Open **Fix offline sync conflicts**, choose **Keep both copies** and submit. After the reply, tap **Changes** and expand `Sources/Sync/ConflictResolver.swift`. Look for `KeepBoth`.
2. Return to the conversation and send “Run the tests”. Allow or deny the simulated command. Try “What changed?” or “Show me the file”.
3. Leave a message half written. Tap the session title and switch to **Cursor pagination for /orders**. On a wide iPad, use **Open beside**. Open **Jobs** from the inspector, then switch back to check your draft.
4. Open **Plan dark mode for the dashboard**, expand the plan and request a revision.
5. In **Document the release process**, send “release questions” to try a multi-part decision. Tap the paperclip for the editor and commands, or tap the model name under the message field and search for `model-58`. Return to **Connect** to reset the sample.

The sample uses the normal screens and protocol with a scripted host in memory. Replies are simulated, not model output. No commands run, no files change and no network socket opens for the sample. The SSH form below the sample button connects to a real host.

## Run on a device

Each GitHub release includes an unsigned `mu-ios-unsigned.ipa` built for `iphoneos` (arm64) and an AltStore/SideStore source manifest (`altstore-source.json`). Sideload it with SideStore, AltStore or Sideloadly using your own Apple ID; for automatic update detection in SideStore or AltStore, add `https://github.com/jacobhak/mu/releases/latest/download/altstore-source.json` as a source. Keep the same bundle ID across updates so the SSH key stored in Keychain remains accessible.

To build from source instead, use `ios/scripts/build.sh iphoneos` to prepare the device library and Swift bindings. The script checks linking without signing. For a Mac without Rust, copy `ios/App`, `ios/MuSpike.xcodeproj`, `ios/Debug.xcconfig`, `ios/build/generated` and `ios/build/lib` together, preserving their relative paths. The library is specific to the device SDK, not interchangeable with the simulator build.

Create `ios/build/Signing.xcconfig` with your Apple development team ID instead of selecting a team in the project editor:

```xcconfig
DEVELOPMENT_TEAM[sdk=iphoneos*] = YOUR_TEAM_ID
```

Xcode and `xcodebuild` read this git-ignored file for Debug builds. If you need a unique bundle ID, add `PRODUCT_BUNDLE_IDENTIFIER[sdk=iphoneos*] = your.bundle.id` there too. Keep the same ID when updating an existing install.

Open `MuSpike.xcodeproj`, select the paired iPhone or iPad and press **⌘R**. Xcode may require Developer Mode on the device. To build a signed app from the repository root instead:

```sh
xcodebuild -project ios/MuSpike.xcodeproj -target MuSpike -configuration Debug \
    -sdk iphoneos -arch arm64 SYMROOT="$PWD/ios/build/xcode" build
```

## Set up a host for SSH

On **Connect**, tap **Set up a new host** for copyable commands. Use a Mac or Linux machine you trust that has the checkout you want to work in and that your iPhone or iPad can reach directly.

1. On the host, [install the CLI](../README.md#get-started) and make sure its SSH server is running. On a Mac, use **System Settings → General → Sharing → Remote Login** and allow the account you intend to use.
2. From another computer, run `ssh you@host 'command -v mu && mu --version'` with the actual SSH account and address. If SSH works but `mu` is missing, put `export PATH="$HOME/.local/bin:$PATH"` in the startup file the host account's non-interactive shell reads (for example `~/.zshenv` for zsh), then repeat the check. See [SSH troubleshooting](../docs/remote.md#check-ssh-and-the-host).
3. Authorize the device. Tap **Show or import SSH key** to see the device's Ed25519 **public** key. Append it to `~/.ssh/authorized_keys` for the host account, not to another user's file. The setup guide can copy the command. The first key request or connection generates an identity if there isn't one. You can instead import an OpenSSH Ed25519 key, optionally protected by a passphrase. Import replaces the identity for **all** saved connections. The decrypted key stays in the device-only Keychain, accessible when unlocked; deleting a saved connection does not revoke access on the server.
4. Verify the server separately. On the host, an administrator can run `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` to get its Ed25519 `SHA256:…` fingerprint. Obtain that fingerprint over a channel you already trust and enter it as **Host key**. The server fingerprint and your device's public key are different. If the app reports a mismatch, don't replace the saved fingerprint until you verify the change with the host owner.

## Connect

Enter the host, port, SSH user, optional mu profile and verified fingerprint, then tap **Connect**. The host must offer an Ed25519 host key and its `mu` must support the [mobile list, detach and host calls](../docs/remote-contracts.md). Message receipts require wire 33 or later. Successful non-loopback connections and recent directories are saved in app preferences.

- **Continue existing work:** Connect to the same host, SSH account and mu profile as your desktop or terminal session. Open its existing row in **Agents** and send a follow-up. Don't tap **+** unless you want a new session. Detach when you're done on this device; **Stop Agent** ends the agent instead. [Switching devices](../docs/remote.md#continue-the-same-session-from-another-device) doesn't move the checkout or session to the phone.
- **Start your first task here:** On a host with wire 57 or later, **Set Up Host** guides a new profile through saving permissions, signing in if needed and picking a model. Choose **This Session Only** or **Save as Default**; model settings and MCP imports are optional and separate. Tap **Done** when ready, choose the project with **+**, then [try a short read-only task](../docs/usage.md#your-first-session). If a setup problem blocks sending, the app keeps the draft for you to send once it's fixed. If the host is already set up, start or open a session from **Agents** without repeating first-run setup.

## Update the host

After connecting, the app checks for mu and configured CLI runtime (Claude Code, Codex, Antigravity) releases in the background. A badge on **Software Updates** (the down arrow in **Agents**) means an update is available. Tap it to review each item, check again, update an individual item or choose **Update All** (which updates CLIs first and mu last). This runs `mu update` / `mu update --runtime <name>` on the connected SSH host, not on the phone.

After updating mu, idle agents running an older build restart immediately. Busy agents keep running so the updater never blocks waiting for long turns, and agents waiting for an answer stay paused. The result shows restart counts or explains what failed.

## Manage a host

Open the gear on the agent list, or **Settings** from a conversation's **⋯** menu. Use **Find a setting** to jump to a section. **Host and profile** identifies the host that will receive changes. These settings work without a conversation.

- **Models** edits the active set's default and other roles, custom roles, their fallback order and failover wait threshold. Switch, create, rename or delete sets. If the host offers an import, preview the changes before confirming it. First-run setup can also offer [Claude Code or Codex model settings](../docs/model-roles.md#importing-claude-code-or-codex-settings), not their logins.
- **Accounts** manages API keys, chat routing, custom endpoints, gateway provider sign-in and ChatGPT sign-in or sign-out. Enter a key in the masked field, or point the host to an environment variable or credential command. The device does not keep the key; saved keys and account tokens stay on the host. An endpoint check runs from the host against the configured URL.
- **Permissions** edits the profile's defaults, read-only bash option, global rules and stored grants for a project directory. This requires wire 43 or later. When open from a conversation, **This session** sets only that session's current permission mode. In the composer, `/permissions` shows the mode and `/permissions ask`, `/permissions edits` or `/permissions yolo` sets it, even while a turn is running.
- **Web Search** chooses the profile’s provider, asks before using a keyless endpoint and shares provider keys with Accounts.
- **MCP Servers** lists, adds, imports and removes servers, enables or disables them, and supports reconnect and OAuth sign-in. Editing server options and inspecting cached tools require wire 44 or later.
- **Memory** opens the host's user and project files, allows in-app editing, shows Git history and supports reverting a change. Set background review and character limits here. This requires wire 44 or later and the host's memory plugin.
- **Dependencies** checks optional tools on the host. Review a plan before asking the host to install, update, activate or remove a managed dependency. External dependencies show instructions instead. Requires wire 37 or later.
- **Agent Defaults** controls idle stop, unattended approval and question deadlines, and automatic compaction after idle. This requires wire 44 or later.
- **Remotes** lists, adds, edits, checks and removes the host's `[remote.NAME]` entries (an ssh alias and optional state key path) in its `config.toml`, with the file each one lives in. **Check** runs `mu remote check` on the host, so ssh runs from the host. These are settings on the host: the app still connects directly over its own saved SSH connection and never goes through a remote. This requires wire 47 or later.
- **Diagnostics** shows the host's home and profile, protocol range, gateway, findings (with suggested fixes, which mu does not run) and whether the host can reach GitHub, and copies the report. **Configuration** reads the host's effective `config.toml` grouped by section with the file each value comes from. Keys, tokens, environment and header values, commands and URLs that carry a password are hidden by the host, so they never reach the app. Both are read only and need wire 48 or later.

## Review pull requests

Open **Settings > Pull Requests**, or tap the linked PR number beside a conversation's status to open its detail sheet. If the session has several links, touch and hold the number to find the others. The host finds its GitHub token (`GH_TOKEN`, `GITHUB_TOKEN` or `gh auth token`) and never sends it to the app.

- **Browse and review (wire 48 or later).** Choose **Review requested**, **Mine** or **This repository** (from a session in a GitHub repository), or search with GitHub's query syntax. Each page shows up to 30 pull requests. PR detail shows checks, reviews, conversation, review threads, commits and **Files changed**. A diff line comment joins your pending review. Tap **Submit review** and choose **Approve**, **Request changes** (with a note) or **Comment** (with a note or pending comments). On your own PR, only **Comment** is available. You can also add a conversation comment or reply to, resolve or reopen a thread.
- **Read the diff.** Filter the file list by name. Open a file to use **Find in diff** across the loaded files or jump to the previous or next inline review thread. In **Diff options**, use **Wrap lines**, **Hide whitespace** or **Side by side** (regular width, at least 700 pt). Long-press a line for **Copy line**. The host limits patch text to 200 KiB per file and 2 MiB per response; the app marks cut-short diffs.
- **Page, scope and mark viewed (wire 49 or later).** Scroll to the end of a feed or search to load the next page when available; on wire 48 you get the first page. In **Diff options > Scope**, choose **Whole PR**, **Since my last review** (if new commits follow your review) or an individual commit. Use the commit arrows to step between commits. Line comments and viewed marks need **Whole PR**. **Mark viewed** saves the mark to GitHub and collapses the diff. **Viewed. Show the diff** reopens it without clearing the mark; tap **Viewed** to undo it.
- **Manage the PR (wire 49 or later).** Open **Merge…** to see available actions or why merging is blocked. Where allowed, merge now, choose **Delete branch after merging**, enable or turn off auto-merge, or choose **Add to merge queue** for a repository that requires it. **More actions** offers **Edit title and description**, **Convert to draft**, close or reopen, and update or delete the branch when permitted. On a draft, **Mark ready for review** is on the detail page. **Merge stack…** merges from the bottom up. From a session, **Rebase stack… > Send to Agent** asks that session's agent to do the rebase; it is not a direct GitHub write.
- **Manage comments, reviews and checks (wire 49 or later).** Tap an eligible conversation comment or an item in **Your pending comments** to edit or delete it. Tap a dismissible review, give a reason and choose **Dismiss review**. Tap a failed or cancelled GitHub Actions job to read, search or copy its log tail (at most 200 lines and 64 KiB). With write access, **Re-run failed checks** reruns failed jobs from the latest eligible workflow runs for the PR head.

The host previews review and management writes before you confirm them. Actions tied to the PR head can be refused if new commits have arrived. Viewing marks are the exception: the tap saves the private mark directly and can be undone.

## Work on a session

- Use **+** or `/new` to start a detached agent in a directory on the host. Leave the host defaults in place or choose a model, thinking level and permissions at launch (wire 45 or later). Pull to refresh or search the agent list. Open a running agent or terminal session, expand **Recent**, or open **Session Archive** from the list or with `/resume`. Recent history covers up to 100 ended sessions across up to five directories. The archive searches all saved sessions in the host profile by title, directory or ID, and opens an existing live session if it is already running. Older hosts offer recent history instead of the full archive. Terminal sessions accept messages and answers but have no restart or stop actions.
- Attaching never displaces anyone. Where the host supports shared sessions, this device, a terminal and other clients all send to the same agent, see the same messages and answer the same pending requests; opening the agent from a second device only supersedes an older connection with the same client ID. A host that still admits one controller refuses this device, so the agent opens as a live, read-only conversation that says to restart the agent to send from here. Nothing is taken over. Swipe a live row or use its context menu to cancel a turn, restart or stop the agent. Detaching leaves the agent running.
- Send text and up to four images (2 MiB combined after conversion). During a turn, Send steers between tool calls. To send after the turn instead, choose **Queue after this turn** in the attachment menu. **Stop** sits beside the activity status, which shows **Compacting context** while the agent summarizes earlier messages. Tap the transcript or drag down to dismiss the keyboard. On iPhone, swipe from the left edge to go back from an inspection to the conversation, then back to the list. Reopening the same agent restores its unsent draft and attachments from memory.
- **Terminal.** When the agent runs a command on a pseudo-terminal (`bash` with `pty`), a **Terminal** button appears on the conversation's status row, orange and labelled **Terminal needs input** while the command waits for the keyboard. It opens a monospaced screen that sizes itself to the window (20 to 300 columns, 5 to 120 rows) and redraws on rotation and Split View. Type with the system or a hardware keyboard; the key row adds Esc, Tab, a sticky Ctrl, the arrows, ^C and ^D. A call's long-press menu also has **Open Terminal**. Input is at most 4 KiB at a time and 64 KiB a second, a paste 16 KiB. **Close** asks before it stops the command; **Hide** leaves it running. Only the controlling device can type; another device or a demoted one sees the output read-only. After a reconnect the screen is rebuilt from the call's output so far and takes input again when the agent offers the terminal back; one that it does not offer stays readable. The screen keeps no scrollback.
- Tap an image in a sent message to zoom in. When you revisit a conversation, the app loads visible images from the host. Older hosts may omit image references from history.
- Answer approvals, questions and text reviews. A command that needs a one-time secret (wire 36 or later) shows its label, variable name, directory and host beside a masked field; **Allow once with secret** sends the value once in the approval and clears the field. Nothing about the secret is logged, kept in the transcript or saved, the field is cleared when the app goes to the background, and it is never restored. Use another client for requests marked unsupported.
- A locked agent shows **Locked**: tapping it offers **Unlock**, which unwraps the agent's data key with this device's SSH key (it must be one the agent lists) and sends it once through the agent's own `state_unlock`. If the key comes from the agent’s own configuration, unlock it on another client.
- Questions open in a sheet, one question at a time with step pills and Back/Next/Skip controls. Swipe down or tap the down arrow to peek at the transcript and composer, then tap **Return to question** to resume without losing your choices or notes.
- A question's option can offer an image, document or link. **View** fetches an image or document (up to 4 MiB) from the agent's host, only when you tap it, and shows it whole. A link asks before it opens in the system browser. A file that exists only on the agent's machine is listed as not viewable here.
- The agent host’s [`[display.usage]`](../docs/config.md) settings control the usage lines in the transcript (wire 55 or later).
- **Stop** (or Escape on a hardware keyboard) interrupts the turn. On wire 55 or later it can also [return your unanswered prompt to the composer](../docs/keys.md).
- The transcript opens on the latest messages. Wire 38 and newer send a snapshot that includes the active turn. Older agents send whole turns, so a long turn can take longer to open. Scroll up to the top (or use **⇧⌘E**) to load one earlier page at a time. If the latest page has only tool activity, updated hosts can include a short preview of the last message from you or the assistant without fetching another page. The transcript stays bounded in memory (5,000 rows, 2 MiB), after which it says older history is not shown. Nothing is saved on the device. The **⋯** menu and **⌥⌘↑/↓** go to the previous or next prompt, **⌃⌘↑** to the top and **⌃⌘↓** to the latest.
- Messages stay visible. **Tool calls** start folded into groups. Tap a group or a call to open or close it. **Cycle Transcript Detail** (**⌃O**) steps through compact, outline (groups open) and expanded (details open). **Show Thinking** (**⌥⌘T**) separates thinking from nearby calls; while it is off, a folded group that the agent is thinking after shows **Thinking** and its seconds so far. Expanded change cards color added and removed lines without removing their markers. Closed, language-tagged code fences and successful file reads with a reported path get syntax highlighting for supported languages within 64 KiB, 2,000 lines and 2,000 bytes per line; other code stays plain.
- Long tool output shows the first 80 lines of retained text, with a **Show all … lines** button. Long-press a tool card and choose **Preview Output** to open that retained text in Quick Look. This won’t recover text the host truncated. **Quick Look** followed by a filename instead fetches the current host file (up to 5 MiB), not a copy from when the tool ran.
- **Background jobs and subagents** follow the conversation: a single command or subagent shows its own collapsed row with elapsed time, and two or more of either kind group into one collapsed row (**Background jobs** or **Subagents**) with running and queued counts. Tap a group for one line per job, and tap a job for its task and retained output. Live updates do not open folds. **Cycle Transcript Detail** resets manual folds: compact folds groups and jobs, outline opens groups, and expanded shows details.
- Elapsed times tick on the device. A **~** marks an estimate while disconnected. Reconnecting restores the host’s times. With wire 42 or later, the transcript keeps recorded durations for turns, tool calls and background jobs, including subagents. Open a folded group to see individual call times. Older history may have no timing records.
- **Find in Conversation** (**⌘F**, **⌘G**/**⇧⌘G** for next and previous match) searches the retained conversation and opens folded matches. **Select Messages** (**⇧⌘S**, the ⋯ menu, a card's long-press menu or the text menu) marks whole blocks for copying or quoting in order.
- Long-press a word in a reply and drag the selection handles across paragraphs, lists, code and table cells. Choose **Copy** or **Quote** from the iOS text menu. **Quote** appends the selection to your draft without sending. Folds, find and selection live in memory with the open conversation.
- Live assistant replies show GitHub callouts, highlighted diffs and commit chips. A diff can name a file in its fence label (`diff src/main.rs`) or patch headers. Tap a `file:line` reference for a read-only preview on the connected host. It opens the current file, not a historical snapshot, and resolves relative paths against the agent’s current directory. Paths with spaces and `:column` suffixes are not supported. Host references are not clickable in archives or child transcripts; commit chips are selectable text.
- The model and thinking selectors sit inside the composer, under the message field, and the active mode is in the attachment menu. **Changes** is in the navigation bar (in the ⋯ menu on hosts with [archiving](#active-and-archived-sessions)). Models come from the host's model list; thinking levels are offered only when the agent reports that its model has them. Keys: **⇧⌘M**, **⇧⌘T** (next thinking level).
- Tap the model in the composer to switch to an assigned `@role` or a model. Tap **Edit** to check or uncheck the models you want in the list, then **Done**. Visibility is shared across clients on the same [host profile](../docs/model-roles.md#modelstoml) (wire 56 or later).
- The thinking selector offers `persistent` only when the host reports that the model supports it (wire 55 or later). When selected, the composer shows `∞` if thinking labels are enabled.
- **Retry** appears beside the status when a failed or stopped turn can be retried, and **⇧⌘Y** does the same from a keyboard. With wire 55 or later, **⇧⌘Y** during an active HTTP request aborts it and sends it again without ending the turn. See [request diagnostics](../docs/usage.md#stalled-model-requests) for `/debug request`.
- Type `/` for suggestions (Tab completes, the arrows choose, Esc closes), or open **Commands** from the attachment menu. `/session` and the context indicator show session details, including the estimated tokens for the next request. Use `/compact [focus]` to ask the host to summarize earlier messages, `/cd <directory>` to move the working directory when idle, `/refresh` to update Git and quota status, or `/reload` to reload host configuration and models. `/fork` continues in a copy and leaves the original in the archive; `/rewind` asks you to choose and confirm a point in the conversation without changing files (wire 45 or later).
- **Move a session.** Choose **⋯ > Host & Agents > Move to Another Host…** or `/move`. Both saved SSH connections must use the same mu version and profile name. The source agent must support schedule checks (wire 46 or later). You must control an idle session with no jobs, terminal, queued messages or scheduled prompts. After confirmation the source agent stops. The phone transfers the session and Git workspace (including uncommitted and untracked files, up to 64 MiB total) over two direct connections. It archives the source only after verifying the destination agent. If the destination might still be running, check it before resuming the source. Never resume both copies. **Open on …** switches the app to the destination.
- `/new`, `/agents`, `/resume`, `/jobs`, `/usage`, `/copy`, `/image` and `/upload` open the native launch form, agent list, archive, Jobs, Usage, transcript selection, photo picker and file upload. `/open` opens the Files inspector. `/settings`, `/roles`, `/modelset`, `/web`, `/login`, `/logout`, `/memory`, `/dependencies` and `/mcp` open the corresponding Settings screens. `/retry`, `/model`, `/thinking`, `/rename`, `/permissions` and host-expanded modes, skills and custom commands remain available. **Leave … mode** leaves the current mode between turns.
- **Host & Agents** in the **⋯** menu also opens `/plans`, `/deliver`, `/schedule`, `/skills`, `/plugins`, `/context` and `/message`. With wire 46, read parked plans for this repository, refine or approve one, or confirm `/deliver` to have the host implement, review and commit it in a separate worktree. `/schedule` creates and manages prompts on the attached agent; pending prompts wait for the active turn to finish and do not survive agent restart. `/message` picks another running agent on the same host and profile without switching conversations. If delivery cannot be confirmed, check with the recipient before sending again.
- `/skills` lists skill descriptions and `/plugins` shows the attached agent's plugin status. `/context` shows blocked context-file imports and trusts granted to the host profile. Interactive attachments can confirm a grant for a blocked directory or revoke a listed grant (wire 46). Browsing does not grant trust or run a skill or plugin. Type [`/context limit max` or `/context limit reset`](../docs/usage.md#context-limit) in the composer to change the active model's limit for this session (wire 58 or later).
- Tap the queue to read pending messages. **Take Back Newest** (wire 45 or later) returns the most recently queued message for editing rather than sending it. If there is already a draft, both remain available under **Restored Drafts**; opening one keeps the other. The attachment menu also opens a full-screen editor, and tapping a thumbnail zooms or removes it.
- Pasted text stays on the device until you send. A message with pastes must fit in a 4 MiB connection frame, including JSON escaping, paste ranges and encoded attachments. Text outside pasted blocks is still limited to 64 KiB. With wire 51 or later the host may save large pastes to private files and put only their references in the prompt; see [`[paste]`](../docs/config.md). Older hosts keep pastes inline and don't preserve paste ranges when returning a queued draft. To resend a large draft taken back from an older host, paste its text again in the composer. A queue update containing several large messages can exceed the frame limit even if each message fits on its own.
- To run a host shell command, type `!cmd` on one line and send it (`!!cmd` leaves the output out of the conversation context). Drafts with pasted text, multiple lines or image attachments are messages, not shell commands. A draft that has had a paste stays literal while editing or undoing it; start a fresh draft to type a command. Shell commands are not retried on reconnect.
- In **Changes**, expand a file and use the arrows to jump between changes. Tap lines, then **Quote** to append excerpts with file and line numbers to the draft without sending. On a wide iPad the diff stays open alongside the draft. There is no `/review` command; review a plan when the agent asks in the conversation.
- Open **Changes** for changes, files, jobs and usage. File previews are limited to 1 MiB. The Files tab's upload button sends one Photos or Files item (up to 4 MiB) to the folder shown, after a confirmation naming the folder and host; it never replaces a file and offers to keep both when the name is taken. In a file, the toolbar shares it, opens it in Quick Look or saves it to Files: the file (up to 5 MiB, one host reply) is downloaded into a private temporary folder that is removed when the sheet closes and at the next launch. Jobs show each background job's state, task, retained output, ports and model. A command job shows the retained tail (up to 16 KiB on the device), not its full output history. A subagent job opens its bounded read-only transcript on wire 46 and updates its actual model label when the host reports a change. Only interactive attachments can stop a job. A progress chip above the composer (for example 2/4) opens the agent's todo list. Usage shows the last seven days and limits from the host. On a wide iPad the inspector opens beside the conversation; in a half-width pane it opens inside that pane.
- On a wide iPad, select a conversation in **Agents**. The sidebar button hides or shows the list. When you reconnect, the app reopens the last selected agent if available. It remembers the agent ID per host and profile, not the conversation or unsent text.
- To compare conversations, choose **Open beside** under the session title or long-press an agent in the sidebar. A blue bar marks the focused pane. **✕** closes the second pane. Each pane has its own composer and inspector. On iPhone or in a narrow window, you see one conversation at a time. Unsent text stays with its agent as you switch.
- While a conversation is open in the foreground, the app checks the host's agents every five seconds and gives a haptic when another agent starts waiting. Tap the waiting banner to switch to that agent. The app checks again on return from the background. Alerts while suspended require [push](#notifications).
- **Dropped connections and backgrounding.** When SSH drops (Wi-Fi/cellular handoff, host outage) the transcript, unsent text and queue stay readable while a spinner indicates reconnection. The core retries at most six times in a row (immediately, then after 1, 2, 4, 8 and 16 seconds), always as the same client, with `reconnect` set and never with takeover; the count restarts only after a caught-up connection has stayed up for 10 seconds, or when the app returns to the foreground. A refusal (wrong wire, not an agent) is not retried. If an older host gave its single controller to another client while the device was away, the connection comes back read-only with the same restart explanation. Backgrounding detaches each session. On return the app opens fresh channels on the same authenticated SSH connection if it is still alive, otherwise it logs in again. A session that already ended gets a fresh non-forcing attach.
- **Delivery.** A message the agent has not receipted when the link drops is sent again, in order and with the same message ID and kind, only when the new connection reports the **same nonempty process token**, negotiated wire is 33 or later and the connection has been given control. A receipt means the agent enqueued it, not that it ran. Otherwise (agent restarted, no token, observer, retries exhausted, session ended) each message is listed in the transcript as `Delivery not confirmed` with its text and is **never** resent automatically: check the conversation, then send it again yourself if needed. Approvals, answers to asks and reviews, and host calls are never replayed: the agent shows what is still pending on the new connection and only that can be answered; an answer sent just before a drop is flagged for you to check. The transcript and delivery state are in memory only; unsent text is kept on disk as described under **Privacy**.
- **Privacy.** The app switcher shows the current screen, including visible conversations, code and drafts. Command secret fields are masked and cleared on backgrounding. Unsent drafts and their images are kept on the device until sent or cleared, so they survive the app being closed, in a file that is readable only while the device is unlocked and left out of backups. The app does not persist secret values, transcripts, requests or delivery state.

## Active and Archived sessions

With a host on wire 53 or later the list's **Recent** section is **Archived**, and every Active session stays listed under its usual heading whether or not an agent runs it. Older hosts keep **Recent** and the live list as before.

- Swipe a row, long-press it, or use the ⋯ menu to **Archive**, **Archive When Finished** (busy), **Cancel Archive** or **Unarchive**. Nothing is offered while a session needs an answer. The list shows **Archived ‘title’ Undo** briefly; Undo is refused if the session has changed since.
- In a conversation the archive button takes the **Changes** button's place (Changes moves to the ⋯ menu and keeps **⇧⌘R**); it shows a filled box while an archive is pending and an unarchive tray when archived. `/archive` and `/unarchive` do the same.
- On a phone, archiving from a conversation returns to the list unless a draft is unsent. A wide iPad keeps the pane. Archiving from elsewhere never closes a conversation you are reading.
- When the agent offers to archive, **Archive Session** appears under its final reply.
- Opening, scrolling and unarchiving a session with no agent reads the stored conversation and starts nothing. An archived one shows **Archived · Unarchive**. Sending starts its agent in the session's directory and then sends; if that directory is gone you are asked for another, and the draft is kept either way.

## Keyboard shortcuts

Keyboard shortcuts include ⌘N for a new agent, ⌘R to refresh the list, ⌘L to focus the composer, Escape to interrupt (or to close the command suggestions) and ⇧⌘R for Changes. In a workspace, ⌃Tab and ⌃⇧Tab show the next or previous agent in the focused pane, ⌘J goes to an agent that is waiting, ⇧⌘B opens the next agent beside, ⌥⌘←/→ moves focus between panes, ⌘W closes the focused pane, and ⇧⌘J and ⇧⌘U open Jobs and Usage. ⌘Return advances or submits the visible question sheet, allows a visible approval once, or sends the message (steers during a turn). ⌘[ and ⌘] step between questions, ⌘1–9 chooses an option of the current question, and ⌥1–9 views its artifact.

## Notifications

An independent, [self-hosted `mu-push` broker](../docs/ios-push.md) per network can send a generic alert when an agent needs input or goes idle. The alert carries only two opaque IDs; tapping it asks the broker, over the SSH connection that enabled it, which session they name, then opens that session live.

- **Web Push (PWA — free, no Apple Developer account needed).** Unsigned/free builds offer **Enable Web Push…** in a saved connection's **⋯** menu. The app generates a registration ID, asks the host's `mu push` over SSH for a short-lived pairing code, and shows the code and broker URL. Add the broker URL to your Home Screen from Safari (**Share → Add to Home Screen**), open **mu Push** from the Home Screen, paste the code, and tap **Enable Notifications**. Tapping a notification opens the PWA and redirects to `mu://push` to open the exact session in the native app. Keep the **mu Push** icon on the Home Screen (a folder or back page is fine); deleting it revokes the browser subscription.
- **Native APNs (paid Apple team, optional).** A free Apple ID cannot sign the push entitlement, so it is off by default. With a paid team, create `ios/build/Push.xcconfig`: `MU_PUSH_ENABLED = YES` and `CODE_SIGN_ENTITLEMENTS[sdk=iphoneos*] = App/Push.entitlements`. The connection menu then offers **Enable Notifications** via the APNs sandbox, and reconnecting refreshes the APNs token automatically.
- **Changed connections.** A registration is bound to the user, host, port, profile and host key it was made with. If the saved connection of that name later differs, nothing is sent to it; **Remove Notification Registration…** clears it here, and the earlier host keeps the registration.
- **Forgetting.** Forgetting a connection with notifications on warns first and offers to disable them (revoking at the broker) before forgetting.
- **Tapping.** A tap from a cold start or while running connects, resolves and opens the session that is live now. If the host cannot be reached the target is kept and the alert offers **Retry**. An ended or locked session is reported, with the agent list shown.
- **Presence.** On wire 61 and later, a session in control tells the agent you are there when its pane is focused or you touch, type or scroll in it (at most once a second), and that you left when it loses focus or the app goes inactive. Polling and incoming messages never count, and an observer sends nothing.

## Build and verify

From the repository root, using an Apple Silicon Mac with Xcode and an installed iOS 26+ simulator runtime:

```sh
offload run --os macos -- scripts/setup-ios.sh
offload run --os macos --fetch ios/build/mu-simulator.zip -- ios/scripts/package-simulator.sh
offload run --os macos -- ios/scripts/build.sh iphoneos
offload run --os macos --fetch ios/build/screenshots -- ios/scripts/smoke.sh
offload run --os macos -- ios/scripts/uitest.sh iphone LayoutUITests
offload run --os macos -- ios/scripts/uitest.sh ipad
```

The build script defaults to `iphonesimulator`. It builds the Rust library, generates Swift bindings with the pinned UniFFI CLI and builds `MuSpike.xcodeproj`. The device build checks linking, not signing or installation.

Keep host and conversation behavior in the Rust library tests. The first-task integration test needs a built `mu` and uses loopback SSH and a fake provider. It does not need a simulator:

```sh
offload run -- bash -ec 'cargo build --locked --bin mu; MU_TEST_BINARY="$PWD/target/debug/mu" cargo test --locked --manifest-path ios/rust/Cargo.toml --lib -- --ignored a_new_profiles_session_only_model'
```

Device preferences, palette, first-session model and pending draft checks run on macOS without UIKit or a simulator:

```sh
offload run --os macos -- bash -c 'swiftc ios/App/Sources/DeviceSettingsStore.swift ios/Tests/DevicePreferencesTests.swift -o "$TMPDIR/device-tests" && "$TMPDIR/device-tests"'
offload run --os macos -- bash -c 'swiftc ios/App/Sources/FirstSessionModels.swift ios/Tests/FirstSessionModelsTests.swift -o "$TMPDIR/first-session-tests" && "$TMPDIR/first-session-tests"'
```

Reserve XCUITest for behavior that requires a running app, such as keyboard placement, transcript gestures and independent iPad panes. `real-host-uitest.sh --core` runs all iPhone tests except `TabletWorkspaceUITests`. `uitest.sh ipad` runs that class and selected cross-device layout checks. For a focused run, pass a class or `Class/testMethod` after the device. Simulator runs on the shared Mac take turns.

`uitest.sh` reuses a simulator per device, uninstalls the app before a serial run and shuts the simulator down afterwards. Parallel workers clone a separate template. Set `MU_UITEST_REUSE_SIM=0` to create a fresh simulator and delete it afterwards. Concurrent runs need distinct `MU_UITEST_OUT` directories; a run that finds the simulator in use takes a temporary one.

To capture screenshots, opt in for the journey you want to inspect. The regular checks do not export a gallery.

```sh
offload run --os macos --fetch ios/build/uitest/screenshots -- env MU_UITEST_SHOTS=1 ios/scripts/uitest.sh iphone ComposerFlowUITests/testDockAnswerFieldAndComposerShareTheKeyboard
```

For first-run UI, `--onboarding` checks the keyboard, model picker, confirmation alert and return to the setup checklist without running reconnect. Enable screenshots to include the guide, recovery, cancelled draft and first reply.

```sh
offload run --os macos -- ios/scripts/real-host-uitest.sh --onboarding
offload run --os macos --fetch ios/build/uitest/screenshots -- env MU_UITEST_SHOTS=1 ios/scripts/real-host-uitest.sh --onboarding
```

`real-host-uitest.sh` runs the composer against a real `mu` in a temporary profile over authenticated loopback SSH. The simulator gets a disposable identity and a prefilled Connect form. The test selects a model, sends a prompt, relaunches, reconnects and sends again; another kills the app with a message half typed and checks that the composer has it after relaunch. A local provider echoes the requested model on each turn. Pass `LayoutUITests` to also check the toolbar, composer and transcript geometry.

```sh
offload run --os macos -- ios/scripts/real-host-uitest.sh
```

`real-host-uitest.sh --lifecycle` runs the archive journey on the same host, with a second conversation left without an agent: swipe to archive, Undo, the Archived section, reading it (the host's command log proves nothing was started), Unarchive, continuing it and accepting the agent's offer. `real-host-uitest.sh --request` checks that restarting a running request with ⇧⌘Y yields a reply and leaves one copy of the original prompt in the transcript and the unsent draft in the composer. Add `MU_UITEST_SHOTS=1` and `--fetch ios/build/uitest/screenshots` for screenshots.

The smoke script creates temporary iPhone 17 and iPad Pro 11-inch (M5) simulators. Pass `iphone` or `ipad` for one device. It checks Keychain restoration and the offline sample entry, decision and follow-up. It then uses an ephemeral identity and a scripted loopback SSH server for these journeys:

- SSH discovery, launch, attach, conversation, history, commands, question artifacts and diff inspection.
- Two echo agents: independent input, jobs and usage on iPad, and draft preservation across switches on iPhone.
- Suspend and resume, a dropped link with two unreceipted messages, and ordered retry with the original IDs. A masked test secret is sent once; the driver checks field clearing and verifies that the session stays visible on deactivation.
- An older host that answers `Busy` to a controlling hello (`-MuResume -MuLegacy`): the app reconnects as an observer, shows the live conversation and one restart explanation, offers no takeover and sends nothing.

Inspect `ios/build/screenshots/` for the resulting screens. The driver invokes app actions. It does not test physical touches, hardware keys, the OS app switcher or an actual Wi-Fi to cellular handoff.

To measure a direct connection and session recovery, run `offload run --os macos -- env MU_SMOKE_TIMINGS=5 MU_SMOKE_RTT_MS=50 ios/scripts/smoke.sh iphone`. The relay adds half the requested delay each way to loopback traffic, not to the TCP handshake. Each pair of launches reports SSH login, discovery, the laid-out Agents list and its refresh, then initial attachment, recovery after two sends lose their receipts, and foreground return. Set `MU_SMOKE_DROP_SSH=1` to disconnect SSH instead of just the agent channel. Times in each phase are cumulative, not additive. The driver skips navigation animations, uses an ephemeral identity and runs a scripted host, not a login shell or real provider.

The Rust project is separate from the desktop workspace. The second command exercises a real mu agent over its Unix socket and through an isolated loopback SSH server with a temporary home and a local test provider:

```sh
offload run -- cargo test --locked --manifest-path ios/rust/Cargo.toml
offload run -- bash -ec 'cargo build --locked --bin mu; MU_TEST_BINARY="$PWD/target/debug/mu" cargo test --locked --manifest-path ios/rust/Cargo.toml --lib -- --ignored'
```
