# mu for iPhone and iPad

This UIKit client (iOS and iPadOS 26+) connects to an SSH host, directly or as a gateway to its session sources. The [app plan](../docs/design/ios-app.md) covers the wider product, including jump hosts, which this build does not support.

## Try it without a mu account

On an Apple Silicon Mac, open an iPhone or iPad in Xcode's Simulator (iOS 26+). Unzip `mu-simulator.zip`, drag `MuSpike.app` onto the simulated home screen and open **mu**. Tap **Explore sample workspace**. You don't need Rust, an SSH host or a model account to run the packaged app.

On a physical iPhone or iPad, use the Debug device build [described below](#run-on-a-device). It includes the same sample workspace.

1. Open **Fix offline sync conflicts**, choose **Keep both copies** and submit. After the reply, tap **Review** and expand `Sources/Sync/ConflictResolver.swift`. Look for `KeepBoth`.
2. Return to the conversation and send “Run the tests”. Allow or deny the simulated command. Try “What changed?” or “Show me the file”.
3. Leave a message half written. Tap the session title and switch to **Cursor pagination for /orders**. On a wide iPad, use **Open beside**. Look under **Review → Jobs**, then switch back to check your draft.
4. Open **Plan dark mode for the dashboard**, expand the plan and request a revision.
5. In **Document the release process**, send “release questions” to try a multi-part decision. Tap the paperclip for the editor and commands, or tap the model name under the message field and search for `model-58`. Return to **Connect** to reset the sample.

The sample uses the normal screens and protocol with a scripted host in memory. Replies are simulated, not model output. No commands run, no files change and no network socket opens for the sample. The SSH form below the sample button connects to a real host.

## Run on a device

Each GitHub release includes an unsigned `mu-ios-unsigned.ipa` built for `iphoneos` (arm64). Sideload it with a re-signing tool such as SideStore, AltStore or Sideloadly using your own Apple ID; keep the same bundle ID across updates so the SSH key stored in Keychain remains accessible.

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

## Connect

Use a test account. Tap **Show or import SSH key**. The first time you request a key or connect, the app generates an Ed25519 identity if none exists. Authorize the displayed **public** key for the account, or import an OpenSSH Ed25519 key, optionally protected by a passphrase. Import replaces the app's one identity for **all** connections. The decrypted key stays in the device-only Keychain, accessible when unlocked. Deleting a saved connection does not revoke a key on the server.

Enter the host, port, user, optional mu profile and independently verified SHA256 fingerprint of the SSH host key. The server must offer a compatible Ed25519 host key and have `mu` on its noninteractive shell's PATH. Update the host before updating the app: its `mu` must support the [mobile list, detach and host calls](../docs/remote-contracts.md). Message receipts require wire 33 or later. Successful non-loopback connections and recent directories are saved in app preferences.

## Work on a session

- Use **+** to start a detached agent in a directory on the host. Pull to refresh or search the agent list. Open a live agent or terminal session, or expand **Recent** to resume an ended session. Search shows matching sessions even when **Recent** is collapsed. Terminal sessions accept messages and answers but have no agent restart or stop actions. History loads only when you expand **Recent** or search. It covers up to 100 ended sessions across up to five directories and is reused until refresh.
- Attaching never displaces anyone. Where the host supports shared sessions, this device, a terminal and other clients all send to the same agent, see the same messages and answer the same pending requests; opening the agent from a second device only supersedes an older connection with the same client ID. A host that still admits one controller refuses this device, so the agent opens as a live, read-only conversation that says to restart the agent to send from here. Nothing is taken over. Swipe a live row or use its context menu to cancel a turn, restart or stop the agent. Detaching leaves the agent running.
- Send text and up to four images (2 MiB combined after conversion). During a turn, Send steers between tool calls. To send after the turn instead, choose **Queue after this turn** in the attachment menu. **Stop** sits beside the activity status, which shows **Compacting context** while the agent summarizes earlier messages. Tap the transcript or drag down to dismiss the keyboard. On iPhone, swipe from the left edge to go back from an inspection to the conversation, then back to the list. Reopening the same agent restores unsent text from memory, not attachments.
- Tap an image in a sent message to zoom in. When you revisit a conversation, the app loads visible images from the host. Older hosts may omit image references from history.
- Answer approvals, questions and text reviews. A command that needs a one-time secret (wire 36 or later) shows its label, variable name, directory and host beside a masked field; **Allow once with secret** sends the value once in the approval and clears the field. Nothing about the secret is logged, kept in the transcript or saved, the field is cleared when the app goes to the background, and it is never restored. Use another client for requests marked unsupported.
- A locked direct-host agent shows **Locked**: tapping it offers **Unlock**, which unwraps the agent's data key with this device's SSH key (it must be one the agent lists) and sends it once through the agent's own `state_unlock`. Through a gateway destination, and for a key that comes from the agent's own configuration, unlock stays on another client.
- A question's option can offer an image, document or link. **View** fetches an image or document (up to 4 MiB) from the agent's host, only when you tap it, and shows it whole. A link asks before it opens in the system browser. A file that exists only on the agent's machine is listed as not viewable here.
- The transcript opens on the latest messages. Wire 38 and newer send a snapshot that includes the active turn. Older agents send whole turns, so a long turn can take longer to open. Scroll up to the top (or use **⇧⌘E**) to load one earlier page at a time. If the latest page has only tool activity, updated hosts can include a short preview of the last message from you or the assistant without fetching another page. The transcript stays bounded in memory (5,000 rows, 2 MiB), after which it says older history is not shown. Nothing is saved on the device. The **⋯** menu and **⌥⌘↑/↓** go to the previous or next prompt, **⌃⌘↑** to the top and **⌃⌘↓** to the latest.
- Messages stay visible. **Tool calls** start folded into groups. Tap a group or a call to open or close it. **Cycle Transcript Detail** (**⌃O**) steps through compact, outline (groups open) and expanded (details open). **Show Thinking** (**⌥⌘T**) separates thinking from nearby calls. Long output shows 80 lines, then **Show all**. Long press a card for copy options.
- **Live jobs** follow the conversation. Tap a running command’s disclosure to switch between its last three lines and the retained output. Cycling transcript detail resets individual job disclosures.
- **Find in Conversation** (**⌘F**, **⌘G**/**⇧⌘G** for next and previous match) searches the retained conversation and opens folded matches. **Select Messages** (**⇧⌘S**, the ⋯ menu, a card's long-press menu or the text menu) lets you select several blocks, then **Copy** or **Quote** puts them, in order, on the pasteboard or into the draft. Folds, find and selection live in memory with the open conversation.
- The model and thinking selectors sit inside the composer, under the message field, and the active mode is in the attachment menu; **Retry** sits beside the status, and **Review** in the navigation bar. Models come from the host's model list; thinking levels are offered only when the agent reports that its model has them; Retry is enabled only after a failed or stopped turn. Keys: **⇧⌘M**, **⇧⌘T** (next thinking level), **⇧⌘Y**.
- Type `/` for suggestions (Tab completes, the arrows choose, Esc closes), or open **Commands** from the attachment menu to search. Supported: `/retry`, `/model`, `/thinking`, `/rename`, host-expanded modes, skills and custom prompts. Choose **Leave … mode** in the attachment menu to leave it between turns.
- The attachment menu also opens a full-screen editor. Tap a thumbnail to zoom or remove it. While the agent works, hold Send to choose between steering and queueing. Tap the queue to read pending messages.
- In **Review**, expand a file and use the arrows to jump between changes. Tap lines, then **Quote** to append excerpts with file and line numbers to the draft without sending. On a wide iPad the diff stays open alongside the draft.
- Open **Review** for changes, files, jobs and usage. File previews are limited to 1 MiB. Jobs show each background job's state, task, newest output, ports and model, and follow the session. Tap a job for its recent output (up to 40 lines, read-only, following the job), and stop a running one by swipe or from its page when this device can send to the session. When the agent keeps a todo list, a progress chip above the composer (for example 2/4) opens it. Full command output history and subagent transcripts are not fetched. Usage shows the last seven days and limits from the host (or, through a gateway, the attached agent) and says so when the peer does not support the call. On a wide single session the inspector opens beside it; in a half-width pane it opens inside that pane.
- On a wide iPad, select a conversation in **Agents**. The sidebar button hides or shows the list. When you reconnect, the app reopens the last selected agent if available. It remembers the agent ID per host, profile and destination, not the conversation or unsent text.
- To compare conversations, choose **Open beside** under the session title or long-press an agent in the sidebar. A blue bar marks the focused pane. **✕** closes the second pane. Each pane has its own composer and inspector. On iPhone or in a narrow window, you see one conversation at a time. Unsent text stays with its agent as you switch.
- While a conversation is open in the foreground, the app checks the destination's agents every five seconds and gives a haptic when another agent starts waiting. Tap the waiting banner to switch to that agent. The app checks again on return from the background; nothing is delivered while suspended.
- **Dropped connections and backgrounding.** When SSH drops (Wi-Fi/cellular handoff, host outage) the transcript, unsent text and queue stay readable while a spinner indicates reconnection. The core retries at most six times in a row (immediately, then after 1, 2, 4, 8 and 16 seconds), always as the same client, with `reconnect` set and never with takeover; the count restarts only after a caught-up connection has stayed up for 10 seconds, or when the app returns to the foreground. A refusal (wrong wire, not an agent) is not retried. If an older host gave its single controller to another client while the device was away, the connection comes back read-only with the same restart explanation. Backgrounding detaches each session. On return the app opens fresh channels on the same authenticated SSH connection if it is still alive, otherwise it logs in again. A session that already ended gets a fresh non-forcing attach.
- **Delivery.** A message the agent has not receipted when the link drops is sent again, in order and with the same message ID and kind, only when the new connection reports the **same nonempty process token**, negotiated wire is 33 or later and the connection has been given control. A receipt means the agent enqueued it, not that it ran. Otherwise (agent restarted, no token, observer, retries exhausted, session ended) each message is listed in the transcript as `Delivery not confirmed` with its text and is **never** resent automatically: check the conversation, then send it again yourself if needed. Approvals, answers to asks and reviews, and host calls are never replayed: the agent shows what is still pending on the new connection and only that can be answered; an answer sent just before a drop is flagged for you to check. Unsent text and the transcript are in memory only; nothing is added to disk.
- **Privacy.** The app switcher shows the current screen, including visible conversations, code and drafts. Command secret fields are masked and cleared on backgrounding. The app does not persist their values, transcripts, drafts, requests or delivery state.

## Gateway destinations

When the SSH host has session sources ([contract D](../docs/remote-contracts.md)), the agent list shows a **destination** menu. Opening it asks `mu host --stdio --sources` for the available destinations. Selecting a destination drops the open session. Everything then runs where the source says:

- The list shows only that destination's live agents, with the actions the source advertised (`cancel`, `stop`). A name the sources no longer list is an error, not an empty list; a remote that answers with no agents is empty.
- **+** runs the source's `new` command with `--dir PATH` for an absolute directory, or none to let the remote choose. `~` is not expanded.
- Opening an agent runs the row's own `attach` command over SSH, never `mu attach --stdio`. A locked agent or a row without `attach` is not opened and shows why. Review and file views ask the attached agent as an observer, so they read the destination's files, never the SSH host's.
- Not available, with an explanation: directory completion, ended-session history and resume, restart, unlock, and the helper (`forward`, `read`, `write`) and `state_key` of a row.

Keyboard shortcuts include ⌘N for a new agent, ⌘R to refresh the list, ⌘L to focus the composer, Escape to interrupt (or to close the command suggestions) and ⇧⌘R for review. In a workspace, ⌃Tab and ⌃⇧Tab show the next or previous agent in the focused pane, ⌘J goes to an agent that is waiting, ⇧⌘B opens the next agent beside, ⌥⌘←/→ moves focus between panes, ⌘W closes the focused pane, and ⇧⌘J and ⇧⌘U open Jobs and Usage. ⌘Return submits the visible request, allows a visible approval once, or sends the message (steers during a turn). ⌘1–9 chooses an option of a visible question and ⌥1–9 views its artifact.

## Build and verify

From the repository root, using an Apple Silicon Mac with Xcode and an installed iOS 26+ simulator runtime:

```sh
offload run --os macos -- scripts/setup-ios.sh
offload run --os macos --fetch ios/build/mu-simulator.zip -- ios/scripts/package-simulator.sh
offload run --os macos -- ios/scripts/build.sh iphoneos
offload run --os macos --fetch ios/build/screenshots -- ios/scripts/smoke.sh
offload run --os macos --fetch ios/build/uitest -- ios/scripts/uitest.sh
offload run --os macos --fetch ios/build/uitest-ipad -- ios/scripts/uitest.sh ipad
```

The build script defaults to `iphonesimulator`. It builds the Rust library, generates Swift bindings with the pinned UniFFI CLI and builds `MuSpike.xcodeproj`. The device build checks linking, not signing or installation.

`uitest.sh` drives the sample with XCUITest. On iPhone it types with the onscreen keyboard, checks answer visibility, cancels and completes swipes, sends a restored draft and exercises transcript tools, model search, modes, image zoom, queueing, approvals and job controls. On iPad it types in two visible sessions and sends one draft without clearing the other. To focus a run, pass the device and a test class or method, e.g. `ios/scripts/uitest.sh iphone ComposerFlowUITests`.

The smoke script creates temporary iPhone 17 and iPad Pro 11-inch (M5) simulators. Pass `iphone` or `ipad` for one device. It checks Keychain restoration and the offline sample entry, decision and follow-up. It then uses an ephemeral identity and a scripted loopback SSH server for these journeys:

- Direct and gateway discovery, launch, attach, conversation, history, commands, question artifacts and diff inspection.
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
