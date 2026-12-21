# Native mu for iPhone and iPad

See the [client guide](../../ios/README.md) for what you can run and the [desktop workflow comparison](ios-parity.md) for gaps. The requirements below describe the target, not a released build.

**V1 must work without a terminal.** From a cold launch with no agents running, choose a host, profile and repository, start work, supervise several agents, inspect the changes, and come back tomorrow to resume the same session. Opening an existing live agent is only one part of that workflow.

Target iOS and iPadOS 26 or later. The device is a remote client, not an agent host. Use UIKit, a Rust core exposed through UniFFI and embedded SSH (`russh`). Require neither a new network listener nor an HTTP bridge nor Tailscale. The user still needs a route to an SSH host.

## Design constraints

- Keep the evolving wire protocol in Rust. Reuse the desktop's interaction rules and presentation where they fit both clients. Do not make extraction of the whole desktop a prerequisite for getting a working app.
- The GPUI web spike showed that most of `mu-front` and many desktop views could compile for WebAssembly after isolating OS services. It did not prove iOS portability. Safari would also need a host bridge and custom canvas selection, keyboard and touch behaviour.
- Use UIKit for scrolling, text layout, selection, gestures and focus. A collection view can recycle variable-height transcript cells; selectable TextKit 2 views provide native editing menus; a text view anchored to `keyboardLayoutGuide` supports interactive dismissal and hardware input. Verify the result under streaming load rather than assuming a frame rate.
- A session is identified by its connection, profile and session ID. Include the source/destination in the connection identity when a gateway exposes multiple remotes. Keep this identity separate from the running process token and the client message sequence. Scope drafts, history, artifacts, provider settings, usage and reconnection state accordingly. A window or pane references a session; it does not own its agent.

## Boundaries

| Layer | Owns |
| --- | --- |
| `mu-common`, `mu-base`, `mu-github`, `mu-front` | Portable domain types, wire framing and negotiation, receipt rules, `AgentView`, composer, dialogs, commands and keymap. Separate transport I/O from protocol state. |
| `mu-ui` | Pure shared presentation and interaction: transcript outline, grouping, folds, rich text, refs and diff rows, composer chips and queue, request models, agent listing, palette, design tokens and icons. Session actions update state and return effects. No GPUI, SSH, clocks, disk or OS callbacks. |
| Desktop adapters | Command and process lifetime, local files, timers, GPUI rendering, windows and tiling. Preserve TUI and desktop behaviour. |
| `mu-ios-core` | Rust async runtime, SSH connections and channels, host verification and signer callbacks, timers, cancellation and reconnection, UniFFI bindings. |
| UIKit app | Native navigation and panes, geometry, shaping, hit testing, accessibility, input, Keychain, protected storage, lifecycle and effect execution. |

Extract a `SessionCore::handle(action) -> Vec<Effect>` incrementally from the desktop controller. Keep send, clipboard, open URL, focus, haptics, scheduling and scroll operations in adapters. Share semantic actions, not a layout tree. Extract PR-specific state only when another renderer needs it.

Pass immutable snapshots and batched insert/update/remove operations across UniFFI, with stable row IDs and revisions. Recover from a missed revision with a fresh snapshot. Coalesce streaming changes off the main thread; a single event can affect multiple rows, jobs, badges, requests and the composer. Define and test text range conversion between Rust and UIKit, including emoji, combining marks, code and selections spanning cells. Preserve the reader's anchor when prepending history, folding work or streaming below a selection. Follow the bottom only when pinned.

## Remote operations

An SSH endpoint can both run agents and act as a gateway to its configured `[sessions] sources`, including `mu remote rows`. Configure the gateway once. Run source commands, helpers and state-key operations where those programs and files live, not on the phone. Do not assume a source ID is a local socket ID. Validate the following against the [remote contracts](../remote-contracts.md) before freezing the transport interface.

| Operation | Direct host | Through a gateway |
| --- | --- | --- |
| Discover | Profile-scoped `mu agent list --json`, ended-session history and host capabilities | Include source rows, destinations and partial failures; distinguish unavailable from empty |
| Browse and inspect | `mu host --stdio` host calls for directory completion, history pages, files, diffs, usage and blobs where supported | Use the destination's host channel or attached agent, not the gateway's filesystem by accident |
| Start or resume | `mu agent --detach` in the requested directory, optionally `--resume`; attach to an existing holder instead of duplicating it | Source `new` with directory and resume arguments where supported |
| Observe or interact | `mu attach --stdio ID`, shared interactive sessions and observers | Source `attach`, `helper` and `state_key` on the gateway |
| Manage | Session commands, detach, cancel, stop and restart | Advertised actions and capabilities; explain unavailable actions |

Support streaming and one-shot operations, separate stderr and exit status, cancellation, timeouts and clean channel shutdown. Pass profile, executable path and working directory explicitly; handle noninteractive SSH environments and quote arguments safely. Test spaces and shell metacharacters. Inventory missing operations before proposing a narrowly scoped host change; do not assume two stdio commands cover everything. Negotiate supported wire versions and give an actionable upgrade error for incompatible peers.

## Delivery phases

Each phase adds a working journey. Run focused tests on both sides of each shared boundary and exercise mobile lifecycle failures from the first slice.

### 0 — Prove the architecture before refactoring desktop

1. Build a reproducible UIKit app for phone and tablet. Use the existing Xcode Mac via `offload run --os macos -- …`; `scripts/setup-ios.sh` adds the pinned toolchain's device and Apple Silicon simulator targets only for iOS developers. Generate Swift bindings and exercise a real Rust round trip in the simulator. A fixture proves the bridge, not the transport.
2. Connect to one real SSH host, verify its key, authenticate, discover and attach to one agent. Use actual Rust wire types, not a Swift protocol clone. Render streamed text, submit a prompt and answer an approval. Measure binding overhead with streaming updates.
3. Lock and reopen, interrupt connectivity, and hand control between desktop and mobile. Test keyboard input, selection, scrolling and reconnect on real iPhone and iPad. Record remaining portability and authentication gaps.

**Development gate:** exercise the client against a real agent, and run discovery, attach, a streaming turn and an approval on phone and tablet simulators. Use this evidence to refine the boundaries. Physical devices, signed builds and the Magic Keyboard are release checks, not prerequisites for continuing development.

### 1 — Portable core and transport

`mu-front` with default features passes `cargo check` for both `aarch64-apple-ios` and `aarch64-apple-ios-sim`. That does not establish that the app links or that process-backed operations can run on a device. Link the actual client before adding feature gates. Isolate OS-only dependencies in `mu-common`, `mu-base`, `mu-github` and `mu-front` only where needed, checking transitive feature activation. Split `attach.rs` handshake, replay and receipt handling from process ownership. Exercise the same protocol over in-memory duplex, desktop command and iOS SSH transports. Keep source execution and host operations explicit.

**Exit:** check portable builds on actual iOS targets as well as `mu-front --no-default-features`; test disconnects and compatibility with older hosts. Build device and simulator libraries and Swift bindings reproducibly. Add mobile build and simulator tests to the Mac CI design, including path coverage for shared crates. Keep normal desktop and Linux build prerequisites unchanged.

### 2 — Shared interaction and presentation

Move one surface at a time with both consumers: theme and Lucide assets, markdown and diffs, transcript projection, request dock, composer, sidebar, palette and session actions. Leave platform geometry, rendering and asynchronous resources outside. Compare desktop renders, not just successful `--shots` execution.

**Exit:** shared behaviour tests, desktop journeys and visual comparisons on Linux and macOS, and simulator tests show equivalent actions and state. CI path filters include `mu-ui`. No full-window or full-transcript rebuild per token.

### 3 — Independent session lifecycle

- Add manual SSH entries, configurable port and remote executable, jump-host support, multiple profiles per host, and destination selection through configured gateways.
- Support generating a key and copying its public key, importing passphrase-protected keys, verifying fingerprints at first use and blocking changed keys until explicitly resolved. Keep imported keys in Keychain; distinguish those from hardware-backed P-256 signing. Handle agent state unlocking independently of SSH login.
- Browse and complete directories remotely, create drafts, search live and ended sessions, resume, rename, observe, join, detach, cancel, stop and restart. Distinguish stopping a turn, detaching a client and stopping an agent. Preserve unsent text across switches.

**Exit:** complete the cold-start journey on a direct host and through a configured remote source. Switch between two profiles on one host without crossing state. Verify unavailable destinations and expired credentials have recoverable errors.

### 4 — Daily conversation

- Stream and page the transcript, fold and expand work, follow or leave the bottom, select across blocks, Copy and Quote. Keep selection stable during updates.
- Support slash completion, history, model/thinking/mode controls, steer, follow-up, queue management, interrupt and retry. Make unsupported host or terminal-only actions explicit.
- Handle approvals, multi-question asks, notes and custom answers, plan review, unlock and masked command secrets. Show ask previews and full image, document and link artifacts before a decision.
- Paste images, capture with the camera, attach from Photos and Files, and zoom transcript previews. Handle denied permissions and failed transfers without losing the draft.
- Map shared actions to touch and keyboard. Cover Enter/Shift+Enter, Esc, history, completion and palette, plus creation, switching, search, transcript navigation, folds, queue controls, requests, settings, review and lifecycle actions. Respect native text editing and input methods.

**Exit:** send an annotated screenshot, compare visual choices, answer a request and steer a running turn using touch alone and then the iPad keyboard. Test Unicode selections and long code blocks.

### 5 — Supervision and review

Show active jobs, full command output, subagent trees and transcripts, parked plans, files and working-tree/branch diffs. Show waiting requests, connection state and usage. Provide foreground alerts, badges and haptics; reconcile pending requests immediately on return. Do not promise delivery while suspended.

On iPhone use stack navigation. On iPad allow two sessions, or a session and its review, jobs, plan or files view, side by side in one window. Preserve focus, drafts and scroll positions through resizing and switching. Keep inactive observers lightweight.

**Exit:** supervise concurrent agents, inspect a child's work and actual changed files before approving the next step, without leaving the app. Verify one pane cannot send input to the other.

### 6 — Reliability and release gate

| Scenario | Required result |
| --- | --- |
| Lock or lose connectivity just after send | Retry eligible unconfirmed messages in order with the same client and message IDs only for the same nonempty process token on negotiated wire ≥33. A receipt means enqueued, not completed. |
| Agent restarts, identity is uncertain, or peer lacks receipts | Surface uncertain delivery and let the user decide; never silently resend. |
| Background while answering a request | Reconcile pending requests and answers on return. Request answers and host calls are not covered by message receipts. |
| Desktop joins while mobile is away | Rejoin without displacing desktop. If an older agent refuses, observe and explain how to restore interaction. |
| App terminated by the OS | Restore workspace, scroll position and unsent drafts without restoring secret input or assuming in-memory delivery state survived. |
| Wi-Fi/cellular handoff or host outage | Reconnect without rebuilding the workspace. Keep readable state and drafts; incomplete listings do not establish exit. |

Test long real transcripts, concurrent streams, history paging, bounded caches, memory pressure and slow networks. Record memory, main-thread work and scroll behaviour on physical devices. Verify VoiceOver, Dynamic Type, contrast, reduced motion and keyboard-only journeys. Protect local data, mask secret fields without hiding the session in the app switcher, exclude secrets from logs and persistence, and provide cache removal. Test host-key changes and profile isolation.

**Exit:** simulator automation plus real-device journeys on phone and tablet, including the minimum OS before release. Document reproducible builds, signing ownership, provisioning, compatibility checks and distribution. Validate the signed artifact before any approved TestFlight release.

### 7 — Extensions and decisions

Independent iPad windows and a share extension can follow v1. Keep session state independent of scene lifetime. Decide full GitHub PR inspection, CI, comments and merge/stack actions separately from mandatory local change review. Before promising background alerts, decide who operates an APNs sender, what leaves the host and how devices are enrolled and revoked. Do not introduce a mandatory service for ordinary use.

Before the relevant live tests, settle the test host/profile and gateway, key onboarding and trust, signing team and device access. Before persistence, settle offline retention and backup policy. Manual connection setup must work without importing SSH config. Track every desktop workflow against [the desktop guide](../desktop-app.md) as supported, adapted or explicitly deferred before declaring v1 complete.
