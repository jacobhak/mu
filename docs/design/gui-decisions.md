# Desktop app: decisions by the owner

Only what the owner said or chose, in their words where there are words. No values, rationale or implementation from the agent. Where the sketch or the other design docs disagree with this file, this file wins and they are wrong. What is not decided is under [Open](#open), without proposals.

Source tags: **S** = said or chose in the session of 2026-11-28. **E** = from earlier sessions, taken from the agent's own summary of them and not re-confirmed; check with the owner before relying on it.

## How the work is done

- **Visual design is not the agent's call.** "Please do not use your own judgement for visual design decisions. Use me." (S)
- **Apple's Human Interface Guidelines are the visual reference,** not the TUI or another editor. "inspiration should be taken from apple's design guidelines rather than the tui or some other random editor." (S)
- **The TUI is the reference for behaviour only.** "The only reason I pointed towards the TUI is because another agent was inventing problems that we're already solved by the tui." (S) Earlier: "When in doubt, the way the tui works is how the gui should work." (S)
- **Sizes are derived, not voted on.** The question is not how many text sizes there should be but how many the UI needs, and they are not decided "based on nothing". Lists of numbers to pick from are useless. (S)
- **The audit of the sketch is agreed** ([gui-sketch-audit.md](gui-sketch-audit.md)): its findings and its rework order, except that layers may alternate. (S)
- **All UI is sketched before implementation starts.** "there's a lot of UI that hasn't been sketched yet right? That should happen before implementation." The list is in [gui-sketch.md, Not sketched yet](gui-sketch.md#not-sketched-yet). (S)
- **Where a reference is needed, find real implementations.** For Catppuccin: "catppuccin looks ridiculously bad in the tui too, so you shouldn't use that as a reference. Find good catpuccin implementation screenshots instead." (S)

## Decided

### Fonts
- **Default is the system:** the system UI font and a system monospace. Fonts are configurable. (S)
- **This matters for the real GUI, not for the sketch.** "This doesn't matter for the sketch, just for the real gui." (S)
- **The previously used faces are not wanted.** "I have not set any of these rules and I think both are ugly fonts." (S) Any earlier rule about which face is used where was not the owner's.
- **The composer input is in the same face as prose** (sans, not monospace). (S)

### Colour
- **Catppuccin Latte is corrected to Catppuccin's own values, in both the sketch's palette and the TUI's palette file:** mauve is used where pink was, and the TUI file is fixed as well. `bright_magenta` is mauve too. (S)
- **The unfocused-tile treatment keeps both the dimming and the sunk background.** (S)
- **The focus ring is `accent_soft`.** (S)
- **A request waiting in an unfocused tile is not dimmed.** (S)

### Icons
- **Lucide** replaces the unicode glyphs. (S)

### Surfaces and contrast
- **Layers may alternate** (a box may be lighter or darker than what it sits in). "I don't agree that they can't be alternating. that is a stupid constraint you made up" (S)
- **A box never has the same background as the tile it sits in.** Backgrounds, foregrounds and the differentiation between layers have to be clearly distinguishable. This was said several times and was not met when the sketch drew the dock, composer and option rows on the tile's own background. (S)
- **The GUI differs from the TUI here by construction.** A terminal has one background; the GUI needs layered surfaces. "The backgrounds and foregrounds in the gui is different by construction from the tui." (S)

### Composer
- **The composer is set apart from every other box by both a border and its own layer.** "it should appear as floating above the content" (S)
- **It floats over the transcript,** which scrolls underneath it. (S)

### Keyboard focus
- **The element that takes the keys gets a focus ring (the dock or the composer).** (S)
- **Tiles and bars have no focus ring;** the unfocused ones are dimmed. "I think we can remove the ring from tiles and tabs" (tabs meaning the bars). This replaces "the tile keeps its own ring as well". (S)
- **The composer recedes while a request waits:** it looks inactive, with no caret and no ring, so only one input on screen looks live. (S)
- **Chosen with it:** an unfocused tile's request shows its selected row in grey and its default button without accent, as macOS draws controls in an inactive window. (S)

### Diffs
- **Whole-line added and removed backgrounds, plus a stronger background on the changed part of a line** (as Delta does). (S) This replaces the earlier "coloured text only" (E).

### Layout and interaction (all E)
- Emacs-like keys.
- Panels separated by hairlines.
- Focus shown by dimming the other tiles (the tile ring was removed later; see Keyboard focus).
- The request dock raised; the composer a card.
- Larger and softer type; depth tuned per theme.
- A lone session tile has a maximum width proportional to the window width, and its content fills the tile.

### The sketch as the visual reference
- **What was still open is settled as the sketch at `b3da1ef` draws it.** Asked to go through the unconfirmed values before planning implementation, the owner chose not to: "We can consider the rest settled". This covers the sizes, spacing, control and row heights and radii taken from the HIG ([gui-sketch-audit.md](gui-sketch-audit.md), "Derived from Apple"), the values the HIG does not give, which palette steps make up the layers and the text hierarchy, the composer's layer in light palettes, and the primary text colour. (S)
- **The sketch is kept as a reference for the implementation,** not deleted. "don't delete the sketch. It's a useful reference for implementation" (S)

### Architecture
- **The configuration UI is designed before implementation is planned:** every TUI setup flow, and how its state moves into the shared crate. (S)
- **Prose blocks hold a shared parsed tree:** the shared crate parses markdown once into a width-free tree, and each UI only lays it out. (S)
- **Tool calls are typed per tool in the shared crate,** so both UIs render the same facts; what the TUI takes from `mu_tools` for this moves to `mu-base`. (S)
- **The smooth reveal is shared:** the shared crate paces streaming text, and both UIs draw what it has revealed. (S)
- **The engineering defaults proposed for the block model and the setup flows are accepted, in two rounds** (recorded as decided in [gui-blocks.md](gui-blocks.md) and section 7 of the wireframes). (S)

### Setup and settings
- **Setup pickers and wizards open in a floating panel** over the layout, as in section 3d of the wireframes. (S)
- **Settings that belong to no session live in a Settings window** (the HIG's, Cmd+,). (S)
- **The embedded terminal is in v1.** "embedded terminal is in scope for v1" (S)
- **Setup never shows a terminal.** "The terminal is only need for implementation details for setup, not GUI" (S)
  - **Gateway sign-in uses the ChatGPT sign-in's screen and steps:** the sign-in link opened in the browser, a waiting state, a paste field for the code or redirect URL as the fallback, then done; "Another provider" is a native picker of the gateway's providers. Showing the program's output as lines with a field per prompt was rejected: "that sounds like terrible ui design". (S)
  - **The app learns the sign-in's steps from a hidden pty** that runs `omp login` and recognises its prompts, for every provider. Checked first, at the owner's request: omp's auth broker has no login; `omp --mode rpc` reports the steps as data but refuses providers that prompt for a secret. The owner chose the pty only. (S)
  - **Files are edited in the app and, by an action, in an external editor:** memory files open in an editor view in the app, with an action that opens them in the OS default app or a GUI `$VISUAL`; the composer grows in place (Ctrl+G), with an action that edits the prompt in the external editor. (S)
- **Masking keeps the TUI's rule:** only a pasted key is masked. (S)
- **The import and trust offers show once per app start, per host.** (S)
- **The session bar's model, thinking and mode chips open pickers in the app.** "the tui doesn't need it though. This is simply a different way to visualise the text-based pickers the tui already has" (S)
- **No setup flow is in the first milestone.** (S)
- **The Settings window has a host picker:** each pane that stores data on a host shows which host it edits and lets you switch. (S)
- **A chip's picker is anchored to the chip,** as a macOS pop-up button. (S)
- **On Linux, Ctrl+Shift+, opens Settings.** (S)
- **Settings panes also cover Notifications (`[notify]`), Keys (`[keys]`) and Status levels (`[status]`).** (S)

### Transcript
- **A failed turn and a skipped tool call stay out of the transcript,** as in the TUI. (S)
- **Folding is per block, plus the global keys:** each block folds on its own, and Ctrl+O and Ctrl+T set the default and refold every block. (S)
- **The todo list is a block of its own,** updated by the latest todo call. (S)
- **Images appear in the transcript in v1:** pasted prompt images and images a tool read. (S)
- **Cut lengths are settings,** with the fold default, `smooth` and the thinking default. (S)
- **In the TUI, a subagent row prints as its job finishes,** as today; the app groups the rows under their parent call. (S)
- **Both UIs show the answered line for every answer,** the TUI included. (S)
- **The TUI keeps the todo list in its HUD only,** as today. (S)

### App, windows and quitting
- **No tray or menu bar item.** "cut the tray" (S)
- **Cmd+Q (the App menu's Quit) ends the app,** as the tray's Quit was to: it stops the agents the app started, asking first when one is busy. This replaces gui.md's "Cmd+Q closes the window only". (S)
- **Closing the last window:** on macOS the app keeps running (Dock); on Linux it quits. (S)
- **The quit alert offers three buttons:** Cancel, Leave Running (and quit), Stop Agents and Quit. (S)
- **The macOS menu bar is the HIG set plus a Session menu:** App, File, Edit, View, Session, Window, Help; every action is in a menu. (S)
- **On Linux, a menu button in the tab bar** opens the same menus. (S)
- **Notifications lead with the session:** title the session's title, subtitle its host (Linux: in the body), body what happened. (S)
- **The first window** shows the agent list in the left bar and one new session tile. (S)

### Sessions
- **Taking control is asked in the dock,** above the composer that holds the typed text, with Cancel and Take Control. (S)
- **A session another connection controls is marked in both the tile header and the composer's placeholder.** (S)
- **The session tile's `⋯` menu holds:** Rename…, Fork, Detach and Close Tile, Stop Agent…. (S)
- **Empty states show nothing:** an empty agent list and a new session's empty transcript have no text or buttons; only the composer's placeholder. (S)
- **Waiting and failure states sit in the dock's place** (attaching and catching up, disconnected or reconnecting, exited, detached, `Busy`, locked). (S)
- **`/resume`, `/plans`, `/rewind`, `/copy` and `/open` open in the palette,** narrowed to their list. (S)
- **`/hotkeys` opens Settings → Keys.** (S)
- **Bare `/agents` and `/remote` focus the agent list.** (S)
- **`/fork` switches the tile to the copy,** as the TUI does. (S)
- **Bare `/upload` opens the OS file chooser.** (S)

### Transcript, cursor and folding
- **A foldable block shows a leading chevron** in place of its icon while the pointer or the transcript cursor is on it. (S)
- **Images are thumbnails** with their label and size; clicking opens the full picture. (S)
- **The open picture looks like Quick Look:** a title bar with the close button and the name and size, then the picture edge to edge, the panel wrapping the picture. (S)
- **The transcript cursor is drawn like selected text,** with marks in a quieter tint and a thin accent bar in the margin. (S)

### Controls and panels
- **Confirmations are HIG alerts.** (S)
- **Forms are grouped forms** (macOS System Settings style). (S)
- **The setup panel is as wide as the palette and as tall as its content,** up to the jump panel's height. (S)
- **The theme picker has no scrim,** so the preview is true. (S)
- **A bar that holds several views is set per bar to stacked or tabbed.** (S)
- **The plan view shows the current plan document.** (S)
- **The files view shows both** the touched and mentioned files and an outline of the working directory. (S)
- **The memory editor opens in a tile.** (S)
- **The agent list's `n` opens a text field under the row.** (S)
- **The engineering defaults for sketching the rest are accepted** as listed in [gui-sketch.md, Not sketched yet](gui-sketch.md#not-sketched-yet). (S)
- **Table rows have no stripes;** the wide agent list and jobs tables keep the audit's rule (no fill except hover and selected). (S)
- **A footer with a third button puts Cancel first:** Cancel · Back · Next, Cancel · Open in Tile · Execute. (S)
- **Key hints, ages and other functional small print use the secondary text level;** tertiary is for placeholders and disabled items. (S)
- **Esc is named by what it does:** "Close" where nothing would change, "Cancel" where a choice or an edit is dropped, "Back" for a step inside a flow, "Not now" for offers. (S)
- **Risky rows are preselected as the TUI preselects them** (MCP Remove…, the project servers' Trust). (S)

### Sessions, hosts and memory (2026-11-30)
- **A new tile creates no session until the first message.** Opening a tile must not spawn an agent; "the session settings can be known, but the session itself shouldn't be created until the first message." Starting it is asynchronous, never on the UI thread. (S)
- **A host process answers host calls for tiles without a session** (`mu host --stdio`, one per host), chosen over local-only drafts and an agent with a deferred session file. (S)
- **Agents no tile shows are followed by slim observers,** one connection each, with no history replay and no transcript, chosen over polling the owner record. (S)
- **The app never keeps entire transcripts in memory:** "that breaks a core promise of mu". (S)
- **Builds for the remediation plan run locally.** (S)
- **Memory limits are fixed values, not settings,** at the defaults proposed: per tile, the visible blocks plus 2 screens above and below and the turn in progress, capped at 1 MB of raw text; attach sends the current and previous turn plus up to 256 KB; an observer lives while its agent runs or waits, plus 60 s. (S)
- **The TUI shares the host code, not the `mu host` process.** (S)
- **A draft's directory and host are pop-up buttons in the tile's header** (the sketch's `Remediation: draft B`), which become the plain title and host once the session starts. After Send the prompt shows at once and "Starting an agent on <host>…" sits in the dock's place; a failed start puts the prompt back in the composer with Close and Try Again; an unreachable host shows in the dock's place with Cancel and Retry Now. (S)
- **Copying a pointer selection is offered by the context menu** (Copy, Copy Block, Quote in Reply, Open Block in Tile) and Cmd+C; no copy button on blocks. Selected text takes the selected-text tint the transcript cursor uses. (S)
- **The app has no ghost text.** The text engine draws nothing after the cursor, so the owner chose to leave the prediction out of the app rather than overlay or relocate it; the terminal keeps it. (S)
- **The transcript window stays bounded by bytes,** as built (`WINDOW_CAP_BYTES`, with `BROWSING_FACTOR` while browsing back), instead of by 2 viewport heights each side; this replaces the viewport wording of the memory-limits decision above. (S)
- **A split divider keeps its hairline under the pointer;** only the pointer changes to the resize pointer (NSSplitView's thin style). (S)

## Assumptions

Owner decisions of 2026-11-28 for the implementation plan:

- **Gateway sign-in uses native steps,** with the hidden pty on the agent's host. (S)
- **Programs the UI runs:** a GUI editor when `$VISUAL` is set, otherwise a terminal tile. (S)
- **The transcript implements gui-blocks.md's model:** folding, images, Todo, Answered, grouping. (S)
- **Plan review is included,** and attaching uses the palette's agent search. (S)

## Open

Nothing visual is open.
