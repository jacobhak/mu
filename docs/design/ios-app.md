# iOS / iPadOS app & pure UI core plan

A native iOS and iPadOS client for `mu` built in **UIKit** on top of a **pure-Rust shared UI core (`mu-ui` + `mu-front`)** exposed via **UniFFI**, connecting to existing `mu` hosts over **embedded SSH (`russh`)** with no HTTP server, no new network listener, and no Tailscale requirement.

---

## Context & findings from the spikes

1. **The phone/iPad is always a remote client.** `mu agent` listens only on a Unix socket (`<profile>/run/<id>.sock`), and iOS apps cannot spawn child processes (`mu attach --stdio`). The wire protocol (currently wire 36, min 26) is internal and evolves with `mu`, so the protocol and state reducer must stay in Rust rather than being re-implemented in Swift.
2. **GPUI Web spike (`gpui-pre-web 0.3.14`) proved high Rust portability, but the wrong mobile trade-off:**
   - ~90.5% of `mu-front` (31k/34k lines) and nearly all `mu-gui` views (`transcript`, `markdown`, `diff`, `dock`, `request`, `composer`, `theme`, Lucide `Assets`) compiled for `wasm32-unknown-unknown` once OS-only modules were gated behind a `native` feature and the `views/input.rs` seam was swapped.
   - However, running in Safari forces an HTTP/WebSocket bridge on the host (which we do not want to require) and imposes an ongoing canvas-on-mobile tax: fighting WebKit over software keyboard re-presentation (same-tick `blur(); focus()` coalescing), no native iOS text selection handles/loupe/callout menu, and desktop-oriented hit targets.
3. **Why UIKit over SwiftUI for the native shell:**
   - The three core surfaces of `mu` are historically SwiftUI's weakest areas:
     - **Streaming, variable-height, pinned-to-bottom transcript:** `UICollectionView` (compositional layout + diffable data source) gives deterministic cell recycling, 120Hz scrolling, and exact `contentOffset` anchoring as tokens stream or work groups fold/expand.
     - **Rich text selection & Quote:** Non-editable selectable `UITextView` (TextKit 2) provides native iOS selection handles, loupe, drag-select, and `editMenu(for:suggestedActions:)` to add **Quote** beside **Copy**.
     - **Composer & hardware keyboard:** `UITextView` + `keyboardLayoutGuide` + `keyboardDismissMode = .interactive` + `UIResponder`/`UIKeyCommand` cleanly handle auto-grow, swipe-to-dismiss keyboard, and reliable `Enter` vs. `Shift+Enter`, `Esc`, `Up` history, `Tab` completion, and `Cmd+K` on iPad keyboards.
   - SwiftUI may still be hosted selectively (`UIHostingController` / `UIHostingConfiguration`) for simple secondary chrome like settings forms, or skipped entirely to avoid a bridging layer.
4. **How much of `mu-gui` is already pure (or nearly pure):**
   - `14.5k` lines across 43 files in `crates/mu-gui/src/` already have zero GPUI imports (`views/transcript/outline.rs`, `views/transcript/presentation.rs`, `views/dock.rs`, `palette.rs`, `cursor.rs`, `session/events.rs`, etc.).
   - Another ~9k lines (`theme.rs`, `views/markdown.rs` span building, `views/diff.rs`, `views/composer.rs` bar/chip/queue logic, `views/agents.rs` + `shell/agents.rs` sidebar listing, `session.rs` + `session/pointer.rs` state machine, `pr_panel.rs`) are coupled to GPUI only through thin wrapper types (`Hsla`, `TextRun`, `Context<Self>`, `Task`).

---

## Target architecture

```text
mu-common / mu-base / mu-github / mu-front
  - Wire 36 framing, handshake, receipts/retry, AgentView, Composer, Dialogs, Keymap
  - Generic async `Transport` trait (no hard-coded tokio::process::Command)
                         │
                         ▼
                       mu-ui  (NEW pure-Rust crate: zero GPUI, zero OS deps)
  - Design tokens (palettes, semantic colors, typography scale, spacing/radius metrics)
  - Bundled Lucide SVG assets & `Icon` enum
  - Transcript projection (`outline`, `presentation`, folds) + neutral `RichText` & diff rows
  - Composer state (`BarFacts`, `Choices`, chip filtering, `QueueRow`, placeholder rules)
  - Request docks (`Approve`, `Ask`, `Plan`, `Secret`) view-models & key/press transitions
  - Agents sidebar listing (host/project grouping, live badges, subagent trees)
  - Pure `SessionCore::handle(Action) -> Vec<Effect>` + `PrCore`
             ┌───────────┴───────────┐
             ▼                       ▼
          mu-gui                mu-ios-core (UniFFI + russh)
  - CommandTransport             - SshTransport (`russh` running existing
    (`mu attach --stdio`,          `mu attach --stdio` & `mu host --stdio`)
     `ssh ... mu attach`)        - Exposes row-granular view-models & actions
  - GPUI renderer + tiling       - Keychain / Secure Enclave signer callback
  - Existing tests & `--shots`           │
                                         ▼
                                      mu-ios (UIKit)
                                 - `UISplitViewController` (agents + session)
                                 - `UICollectionView` + DiffableDataSource
                                 - TextKit 2 `UITextView` (`RichText` -> `NSAttributedString`)
                                 - `UITextView` composer + `keyboardLayoutGuide` + `UIKeyCommand`
```

### Where the purity boundary sits

- **Pure in Rust (`mu-front` + `mu-ui`):** protocol framing, SSH transport, session/dialog/composer state machines, transcript grouping and folding, inline markdown/ref/diff span generation (`RichText`), copy/quote text extraction, design tokens, icons, and effect lists (`SendWire`, `Copy`, `Quote`, `OpenUrl`, `ScrollToBottom`, `Haptic`).
- **Native in UIKit / GPUI:** layout geometry, scroll physics, text shaping, hit-testing, and gestures. Do **not** push Flexbox/box-tree layout across FFI.
- **Coarse, row-granular FFI boundary:** UniFFI passes stable `RowId`s and immutable row view-models (`OutlineRow`, `RichText`, `DockModel`, `ComposerBarModel`, `SessionListRow`). During token streaming, only the active row changes so `UICollectionViewDiffableDataSource` reconfigures a single cell cleanly at 60/120Hz.

---

## Phased implementation plan

Phases 1–5 are pure Rust refactors that `mu-gui` consumes immediately, verified continuously on Linux and macOS CI by existing tests and `--shots` renders — no Xcode is needed until Phase 6.

### Phase 1 — Portable core crates (`native` feature flag)
- Add a default-on `native` Cargo feature to `mu-common`, `mu-base`, `mu-github`, and `mu-front` so non-desktop targets can compile with `default-features = false`.
- Gate OS-only modules (Unix sockets, `tokio::process`, `libc`, `notify`, `reqwest`/`rustls`, local config/history disk I/O) behind `#[cfg(feature = "native")]`.
- Keep wire framing types, `AgentView`, `Composer`, `Dialogs`, `Keymap`, `Markdown`, `diffview`, `mu_github::{refs, repo::Repo, stack, types}`, and pure `host` models always compiled.
- **Done when:** `cargo check -p mu-front --no-default-features` (and target check once iOS SDK is available) passes with zero warnings, and all existing workspace tests pass unchanged with default features.

### Phase 2 — Abstract `Transport` in `mu-front`
- Split wire framing, handshake, receipts/retry, and reconnect logic in `crates/mu-front/src/attach.rs` (and `host/sessions.rs` / `host/usage/remote.rs`) away from `tokio::process::Command`.
- Introduce a minimal async byte-stream `Transport` trait (`AsyncRead + AsyncWrite + Send + Unpin`) and a `HostTransport` for one-shot/streaming `mu host --stdio` calls.
- Implement `CommandTransport` under `#[cfg(feature = "native")]` for desktop/TUI (`mu attach --stdio`, `ssh <host> mu attach --stdio`).
- **Done when:** `mu-front`'s attach/reconnect tests run over an in-memory duplex transport with `default-features = false`, and TUI/`mu-gui` use `CommandTransport` with identical behavior.

### Phase 3 — Create `mu-ui`: tokens, icons, `RichText`, and diffs
- Add workspace crate `crates/mu-ui` with **no GPUI and no OS dependencies**.
- Move design tokens out of `crates/mu-gui/src/theme.rs` into `mu-ui::theme` (pure `Color`, `FontWeight`, `Shadow`, `TextStyle`, `metrics`, palettes); `mu-gui::theme` becomes a thin conversion wrapper (`Into<gpui::Hsla>`, etc.).
- Move `Icon` enum + embedded Lucide SVG bytes (`crates/mu-gui/assets/icons/*.svg`) into `mu-ui::assets`.
- Extract a platform-neutral `RichText { text: String, spans: Vec<Span> }` (bold, italic, code, strike, color role, link/ref target) and move `views/markdown.rs` inline/block resolution + `views/diff.rs` (`Kind`, `Row`, `Piece`) into `mu-ui`.
- **Done when:** `mu-gui` renders markdown, diffs, and icons from `mu-ui` types, and `scripts/gui-checks.sh` (unit tests + `--shots`) passes with no visual regressions.

### Phase 4 — Move pure UI projections into `mu-ui`
- Move the already-pure projection modules out of `mu-gui` into `mu-ui`:
  - `views/transcript/outline.rs` and `views/transcript/presentation.rs`
  - `views/dock.rs` (`Approve`, `Ask`, `Plan`, secret prompts)
  - `palette.rs` and `cursor.rs`
- Extract the pure view-model logic out of:
  - `views/composer.rs` (`BarFacts`, `Choices`, chip filtering, `QueueRow`, placeholder rules)
  - `views/agents.rs` and `shell/agents.rs` (`Listing`, host/project grouping, status badges, subagent trees)
- **Done when:** `mu-gui`'s transcript, dock, composer, and agent sidebar are thin GPUI element builders over `mu-ui` view-models, with existing tests moved alongside their pure modules in `mu-ui`.

### Phase 5 — Pure `SessionCore` (and `PrCore`)
- Extract the session controller from `crates/mu-gui/src/session.rs` and `session/pointer.rs` into `mu-ui::session::SessionCore`:
  - `SessionCore::handle(&mut self, action: SessionAction) -> Vec<SessionEffect>` covering wire events, attach/reconnect/takeover state, composer routing, slash commands, dialog actions, copy/quote extraction from selections, and new-session `Draft` state.
  - Effects (`SendWire`, `CopyText`, `OpenUrl`, `Notify`, `ScrollToBottom`, `FocusComposer`, etc.) are executed by `mu-gui` on desktop and by `mu-ios` on iOS.
- Similarly extract `PrCore` (`MergePlan`, `StackPlan`, validation) if PR inspection is included in later iOS phases.
- **Done when:** `mu-gui`'s `SessionView` delegates state transitions to `SessionCore` and all `mu-gui` e2e journeys pass.

### Phase 6 — `mu-ios-core` (UniFFI + embedded `russh`)
- **Prerequisite:** Install Xcode + iOS simulator runtime on the LAN Mac (via a new idempotent `scripts/setup-mac-xcode.sh` in `dev-vm-setup`, fed an Apple-signed `.xip`).
- Add `crates/mu-ios-core` compiling for `aarch64-apple-ios` and `aarch64-apple-ios-sim`, exporting Swift bindings via `uniffi`.
- Implement `SshTransport` with `russh`:
  - Runs `mu attach --stdio <id>` and `mu host --stdio` over SSH exec channels — no server-side changes, no HTTP/WebSocket bridge, no Tailscale requirement.
  - Supports host key verification (TOFU + stored fingerprints) and pluggable signing callback so private keys live in iOS Keychain / Secure Enclave.
  - Handles iOS background/foreground socket drops cleanly via wire ≥33 reconnect + receipt replay.
- Expose a coarse, diff-friendly API to Swift: host/session list snapshots, transcript row diffs (`RowId` + `OutlineRow` + `RichText`), dock view-model, composer bar model, and `dispatch(action)`.
- **Done when:** `mu-ios-core` builds an XCFramework on `offload --os macos`, passes mock-SSH integration tests, and attaches to a live `mu agent` over SSH from the iOS simulator.

### Phase 7 — `mu-ios` UIKit MVP
- **v1 scope:** connect to configured SSH hosts, browse/switch live sessions, read streaming transcripts, answer approvals/ask/plan prompts, and send prompts/slash commands (with full iPad hardware keyboard support).
- **UIKit structure:**
  - `UISplitViewController`: agents sidebar (from `mu-ui::agents::Listing`) + active session detail (collapses to navigation stack on iPhone).
  - Transcript: `UICollectionView` (compositional layout + `UICollectionViewDiffableDataSource`) backed by `mu-ui` `RowId`s; prose/code/diff cells rendered with non-editable selectable TextKit 2 `UITextView` (`RichText` → `NSAttributedString`) + custom `editMenu(for:suggestedActions:)` for **Copy** and **Quote**.
  - Request dock: native UIKit card pinned above composer driven by `mu-ui::dock`, with tap targets and `1`–`9` / `Enter` / `Esc` hardware-key shortcuts.
  - Composer: auto-growing `UITextView` anchored to `view.keyboardLayoutGuide`, `keyboardDismissMode = .interactive` on the transcript, session-bar chips (Model / Thinking / Mode sheets) and slash-command completion popover driven by `mu-ui::composer`.
  - Hardware keyboard: `UIKeyCommand` routing (`Enter` submit, `Shift+Enter` newline, `Esc` abort/cancel, `Up`/`Down` history, `Tab` completion, `Cmd+K` palette).
  - Styling: `UIColor` + `UIFont` + metrics mapped directly from `mu-ui::theme` (matching `mu-gui`'s palettes) and Lucide SVGs from `mu-ui::assets`.
- **Done when:** Runs on real iPad and iPhone via Xcode/TestFlight against a real `mu` host over SSH; verified on streaming turns, fold/expand, text selection + Quote, approval flows, background/foreground reconnect, and iPad Magic Keyboard shortcuts.

### Phase 8 — Post-MVP (explicitly deferred)
- Starting new sessions (`Draft` + remote directory completion), image attachments/previews, PR panel, iPad multi-window (`UIScene`), and push notifications for approvals while backgrounded (requires an APNs sender service — deferred until v1 is proven in daily use).

---

## Open decisions to confirm before Phase 6

1. **SSH key onboarding on iOS:** Generate an Ed25519/P-256 keypair on-device (Keychain/Secure Enclave) with one-tap copy of the public key, import an existing OpenSSH key, or both?
2. **Host discovery:** Manual SSH host entries (`user@host[:port]`, optional jump host) stored in iOS Keychain/UserDefaults, or also import from `~/.ssh/config`?
3. **v1 scope cut:** Confirm whether starting new agents (`Draft`) stays in Phase 8 or moves into v1.
