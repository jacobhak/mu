# Desktop app: semantic transcript blocks

Status: design only, drafted 2026-11-28. Nothing here is built yet. Read with [gui.md](gui.md) (shared crate, first milestone), [gui-wireframes.md](gui-wireframes.md) section 2 (transcript) and section 3 (requests), and [gui-decisions.md](gui-decisions.md) ("Architecture"), which this doc follows. Code references are `file:line` on this branch; a path is shortened to its file name after its first mention. `mu-front` and `Conversation` are working names.

The transcript model lives in `mu-front`. It is width-free, holds source data rather than text, and changes only through events, requests and local inputs. The TUI and the app each lay blocks out; neither owns transcript state.

## 1. Blocks

### 1.1 The model

- **`Conversation` is the one state object.** It holds the ordered blocks, the turn record, the reveal state (section 4), the request queue (5.3) and the session state that is not transcript (status, jobs, queue). It replaces the transcript-owning parts of `AgentView` and `Transcript` (`crates/mu-tui/src/app/agent_view.rs:125-168`, `crates/mu-tui/src/chat/transcript.rs:29-57`).
- **Each block has an id, an origin and a state.** `BlockId` comes from a counter in the conversation and is reset with it. `Origin` is `Agent` for blocks made from an `AgentEvent`, and `Client` for local notices (5.6). `State` is `Open` or `Closed`; a kind may add its own sub-state.
- **A block may carry a key.** A key lets later facts find their block: `Call(call id)`, `Job(job name)`, `Request(request id)`. These are identities the events already carry (`crates/mu-base/src/events.rs:586-599`, `:509-511`; `crates/mu-base/src/wire.rs:68-87`).
- **Time and fold are data.** `Timing` and `Fold` are fields of a block, not text (section 6).
- **A closed block is final.** A fact that arrives later is a new block that names the old one through its key. The TUI's scrollback depends on this (section 7). The app may still update a block in place. The `Todo` block is never closed and is updated in place (1.2).

### 1.2 Kinds

| Kind | Holds (source data) | Opened by | Open while | Closes on | Later facts |
|---|---|---|---|---|---|
| `User` | text; `command` (the slash command it came from); skill call parsed from the text; images (1.4) | `UserPrompt` (`events.rs:574`); steer (`crates/mu-agent/src/agent/inbox.rs:11-14`); stored `UserPrompt` (`message.rs:372`) | never: closed at once | | none |
| `Woken` | cause: `jobs` and `notify` flags (notes) | `Woken { jobs, notify }` (`events.rs:572`), at the wake (`turn.rs:224-229`) | | | none |
| `Thinking` | raw markdown; `Timing`; `Fold` | `Thinking` (`events.rs:576`) | thinking text arrives | the next event that is not thinking (`agent_view.rs:283`, `:299`); turn end (`transcript.rs:243-251`) | none |
| `Prose` | source text; `Tree` (section 2) | `Text` (`events.rs:575`) | text arrives | a stable top-level node (2.2); `BlockEnd` (`agent_view.rs:292-296`); turn end (`transcript.rs:243-251`); retry (`transcript.rs:255-263`) | none |
| `Call` | name; typed `ToolKind` (section 3); args, partial while streaming; `LiveOutput`; result `ToolOutput`; `Timing`; `Fold` | `ToolCallStart` (`events.rs:586`), or `ToolStart` for a call that was not streamed (`events.rs:595`) | `Streaming`, then `Running` | `ToolEnd` (`events.rs:625`), which ends in `Done` | none: live output is state of the open block |
| `Pty` | as `Call`, for a `bash` call with `pty: true`; the raw output and the reply handles of `PtyOpen` (screen state: notes) | `ToolStart` showing `pty: true` (`events.rs:595`), or a streamed `Call` that changes kind (notes); the reply handles come from `PtyOpen` (`events.rs:605-611`) | `Streaming`, then `Running` | `ToolEnd` (`events.rs:625`) | none: terminal output is state of the open block |
| `JobResult` | `Job` key; kind (`bash` or `subagent`, `events.rs:494-498`); command or task; output tail; `Timing`; exit or state note; for a subagent its first result line (1.3) and `cost: Pending / Known / Unknown` | a finished job in a `Jobs` snapshot, once per name (`agent_view.rs:372-399`) | a subagent's cost is being read (`agent_view.rs:378-383`) | cost known or unknown | cost (`agent_view.rs:669-672`) |
| `Notice` | text | `Notice` (`events.rs:636`); `Compacted` (`events.rs:644-647`); `JobsDelivered` (`events.rs:651`); `PlanParked` (`events.rs:680-683`); `[aborted]` (`agent_view.rs:457-459`); client notices (5.6) | | | none |
| `Error` | text | `Error` (`events.rs:642`); client errors (5.6) | | | none |
| `Retry` | attempt, max attempts, reason, `delay`, `until` when the wait is long (`agent_view.rs:362-363`) | `Retry` (`events.rs:630-635`) | the wait runs | the next attempt's first event (`transcript.rs:255-263`); turn end | the countdown is drawn from `until` in the viewport, as in the TUI (notes) |
| `Compaction` | `Running`, or `Done { before, after }` | `Compacting` (`events.rs:643`) | until `Compacted` | `Compacted` (`events.rs:644-647`) | none |
| `Answered` | request kind, summary, answer, who answered and from where (5.3) | `WireEvent::Answered` (5.3) | | | none |
| `ParkedPlan` | plan id, path | `PlanParked` (`events.rs:680-683`) | | | none |
| `Todo` | phases of the latest todo call or `Todo` event | a todo call (3.2), or `Todo` (`events.rs:619`), whichever comes first | the whole session | never: updated in place (notes) | the next todo call or `Todo` event replaces the list |

Notes per kind:

- **`User`.** The prompt is markdown with links off (`blocks.rs:99`). The skill envelope is parsed out of the text (`blocks.rs:125-145`) and its body is not shown. Its images are in the block (1.4).
- **`Woken`.** Its cause is two flags from the wake (`turn.rs:224-229`): `jobs`, finished jobs were handed to the model, and `notify`, a `mu notify` message arrived. Both may be set.
- **`Call`.** One block per call; parallel calls keep their own blocks. A `bash` call that started a background job has `BashMeta.background` set (`crates/mu-base/src/tool.rs:47-50`). It closes as "started job" (`blocks.rs:488-491`), and its result is a `JobResult` when the job ends (`agent_view.rs:384-397`).
- **`Pty`.** A streamed `Call` changes kind to `Pty` in place at its `ToolStart`, when its args are whole and show `pty: true`. It has the facts of `Bash` (3.1) and its raw output, which is kept unsanitised (2.2). Each UI keeps its own screen state, parsed from that output: the TUI in `panels/ptyview.rs`, the app in `alacritty_terminal`.
- **`Todo`.** A todo call makes no `Call` block: it sets the list of the `Todo` block. The block is open for the whole session. After a resume the `Todo` event, which carries the current phases (`events.rs:618-619`), updates it. The TUI shows it in the viewport only, as the todo HUD does today, and prints nothing to scrollback for it.
- **`JobResult`.** The TUI commits a finished subagent's row only after its cost has been read (`agent_view.rs:378-383`, `:703-710`). The cost wait is therefore the same in both UIs, as a state of the open block.
- **`Retry` and `Compaction`.** Their spinner and countdown are drawn in the viewport (`agent_view.rs:553-559`) and are not in scrollback. The block is the record of the event.
- **Not blocks.** The turn record: `TurnStart`, `TurnMark` (`events.rs:566-569`), `TurnEnd`, `TurnFailed`. A turn's visible outcome is a `Notice` (aborted, `agent_view.rs:457-459`) or an `Error`. `TurnFailed` and `ToolSkipped` make no block, as in the TUI (`agent_view.rs:465-468`, `:467`): wireframes 2a draw a failed end and a skipped call, and the decision keeps both out of the transcript. Session state: `Status`, `ThinkingLevel`, `PermissionMode`, `Cwd`, `Queue`, `QueuePopped`, `QueuedDropped`, `Jobs` (the live job list, `agent_view.rs:372-405`), `PlanList`, `RewindPoints`, `Exit`. `ChildEntry` is not session state: it feeds a subagent's `Conversation` (5.2).
- **Running jobs** are session state, drawn in the viewport (`agent_view.rs:533-552`), until they finish and become a `JobResult`.

### 1.3 Groups

- **Subagents are a group in the wireframes**, one row per job (wireframes 2a). Today each finished row is a committed line of its own (`agent_view.rs:390-395`). The group is a view over the turn's `JobResult` blocks, keyed by the call that started each job. `SubagentStatus` gets that call as `call` (`events.rs:510-541`); a bash job already has it (`bash.rs:425`). Its first result line is a `SubagentStatus` field too, set when the job ends. The two UIs differ in shape. The app groups the rows under their parent call. The TUI prints each row as its job finishes, with its parent call named on it, as today; a printed row is never regrouped.

### 1.4 Images

Images are in the transcript in v1 (gui-decisions.md, "Transcript"): pasted prompt images and images a tool read.

- **Wire.** Images cross the wire in the observer wire bump (gui.md, "Order after that", step 1), with the events that carry their text.
  - `UserPrompt` carries the whole `UserInput`: text, images and `command` (`message.rs:139-145`), as `UserPrompt { text, images, command }`. Today it carries text only (`events.rs:574`).
  - `ToolOutput.images` loses its `serde(skip)` (`tool.rs:94-96`), so `ToolEnd` carries them. Both use `message::Image`, base64 data and a MIME type (`message.rs:130-136`), as now.
- **Stored.** The session keeps the same images. A stored user message keeps them as `Block::Image` (`message.rs:272-273`), and a stored tool result keeps a tool's images in its content (`crates/mu-agent/src/agent/tool_exec.rs:120`). `history_events` reads them back (`message.rs:361-402`), where `text_of` and `from_stored` (`tool.rs:154-158`) drop them now. It also reads `command` from `Message::User`.
- **Block.** A `User` block holds its images and its `command`. A `Call` holds `ToolOutput.images` after its result. An image is its MIME type, its byte count and, once held, its bytes (Cost); the block holds no path. mu-front holds the bytes, and the app decodes them in its layout.
- **Layout.** The app draws each image as the image chip of the sketch, an icon, a label and a size (`sketch/gui/src/views/transcript.rs:101-115`), under the text of a user block and after a call's result. A prompt image is labelled `image N`, numbered within its prompt (sketch `data.rs:596`). A read image takes the path of its `Read` block. The size is the byte count of the image.
- **TUI.** The TUI keeps its one-line summary: one line per image, with the same label and size, and no picture. A read keeps the `Image: …` line of its result (`crates/mu-tools/src/tools/read.rs:488`).
- **Read.** The `Read` kind's image flag comes from `ToolMeta` (3.2), not from the text prefix.
- **Cost.** Catch-up sends the images of the turn in progress in full, with the history (5.5). Older images go as metadata only: MIME type, byte count and label. When the app shows such a block it asks mu-front for the bytes. mu-front makes a host call, as `SubagentCost` does (5.4), naming the image by the stored message it is in and its place in that message. The result comes back as a `Local` input (5.6) and fills the block. The TUI draws no pictures, so it never asks.

## 2. Prose tree

### 2.1 Node and inline types

The tree has no width, colour, prefix or wrapping. Its shape follows the distinctions `text/markdown.rs` already makes (`markdown.rs:262-356` for blocks, `:359-421` for inlines).

- **`Node`:** `Paragraph(inlines)`, `Heading { level, inlines }`, `Quote(nodes)`, `List { start, tight, items }` with `Item { task: Option<bool>, nodes }`, `Code { lang, text }`, `Table { align, head, rows, source }`, `Rule`, `Html(text)`. An unknown container is replaced by its children (`markdown.rs:337-343`).
- **`Inline`:** `Text { text, bold, italic, strike }`, `Code(text)`, `Link { url, inlines }`, `Image { url, alt }`, `Break { hard }`. A bare URL in prose is a `Link` (2.3).
- **`Table.source`** is kept for the source fallback of `markdown.rs:523`: when the cells do not fit, the source is shown, as in the TUI today.

### 2.2 Streaming

- **Revealed text is appended in order.** The open `Prose` block's source is the text up to the reveal cursor (section 4), appended run by run (`transcript.rs:132-136`). A delta with no line end is not parsed (`transcript.rs:137-139`).
- **The stable prefix freezes nodes.** `markdown::stable_prefix` (`markdown.rs:149-170`) returns the byte offset up to which the source is complete. Nodes before it are frozen. The open tail is re-parsed when it changes. An open list, quote, table or code fence stays in the tail (`markdown.rs:145-148`).
- **A stable top-level node closes the `Prose` block.** The TUI prints the frozen nodes at once, as it does today (`transcript.rs:141-146`); the text after them opens a new `Prose` block. A reply can therefore be several `Prose` blocks, and `/copy` joins them (5.7).
- **A table waits for the blank line after it** (`markdown.rs:145-148`, `:165-166`), as today.
- **Reference definitions** (`[x]: url`) are collected from frozen text (`markdown::reference_defs`, `markdown.rs:174-186`) and used when the tail is parsed. Today they are prepended to the source (`transcript.rs:121-123`, `:280-281`). That trick stays inside mu-front. The tree never holds a definition as source.
- **`BlockEnd` closes the block.** The rest of the source is parsed and frozen (`transcript.rs:220-225`), and the text is kept for `/copy` (`transcript.rs:229-235`).
- **Thinking uses the same tree.** Thinking is rendered as markdown today (`blocks.rs:833-846`), with the same stable-prefix rule (`transcript.rs:159-171`). Its roles differ, not its parse (6.1).
- **Control characters are removed once, at ingest,** with `mu_base::text::sanitize`, for every text a block takes: prompts, prose, thinking, tool text and live output. Today that happens at layout, in `markdown.rs:603` and `text/line.rs:21`. Pty output is not sanitised: it is terminal data, and the terminal reads its escapes (1.2 `Pty`).

### 2.3 Parse modes

- **Prose from the agent** is parsed with bare URLs linked (`markdown.rs:49-51`, `:212-224`). The URL scan and the link check (`markdown.rs:100-140`, `text/line.rs:37-46`) move with the parser.
- **User prompts** are parsed without links (`blocks.rs:99`) after `end_quotes` (`blocks.rs:75-94`). `end_quotes` is a parse step and moves too.
- **Tool text** is not markdown, except the `review` result (`blocks.rs:562-567`) and the `ask` question context, which is inline markdown only (`blocks.rs:656`). The tool kind chooses the mode (3.2).

### 2.4 What the TUI layout keeps from `markdown.rs`

The TUI's layout of the tree keeps today's rendering:

- a blank row between blocks, none between the items of a tight list (`markdown.rs:238-258`);
- `• ` and `n. ` markers in the list-marker role (`markdown.rs:423-468`), and `☐ ` and `☑ ` for task items (`markdown.rs:377`);
- a heading with a faint `#` prefix and a bold tool-role body (`markdown.rs:20-24`, `:271-280`);
- a quote bar `▏ ` and a muted italic body (`markdown.rs:281-300`);
- fenced code with its language label, a two-column body indent, and syntax colour when the language is known (`markdown.rs:599-619`);
- a rule of up to 80 columns (`markdown.rs:333-336`);
- tables in box drawing, with alignment, and shrinking to the word floor (`markdown.rs:470-595`), or to the source where the cells do not fit (2.1);
- links in the link role with underline, and a faint ` (url)` when the text differs from the URL (`markdown.rs:390-411`), and an OSC 8 hyperlink where the URL is writable (`text/line.rs:12-14`, `:37-46`).

## 3. Typed tool blocks

### 3.1 The enum

One variant per tool that the TUI renders specially, and `Other`. The variant holds the facts the renderer needs, not the text.

```
Read   { path, lines, image }        blocks.rs:552-559   FileMeta (tool.rs:60-69)
Write  { path, plan, lines, diff }   blocks.rs:515-550   FileMeta.plan (tool.rs:68)
Edit   { path, diff, adds, dels }    blocks.rs:520-541
Bash   { command, background, timeout, output, meta }   blocks.rs:374-417, 485-501; BashMeta (tool.rs:34-58)
Grep   { pattern, matches }          blocks.rs:560
Glob   { pattern, files }            blocks.rs:561
Todo   { op, phases }                blocks.rs:586-593, 601-639; details (todo.rs:453, :460)
Ask    { questions, answers }        blocks.rs:568, :643-696
Chart  { chart }                     blocks.rs:569-582
Review { body, verdict }             blocks.rs:562-567
Task   { text }                      blocks.rs:583-585
Other  { name, text, target }        blocks.rs:594; header target blocks.rs:161-178
```

- `Other` covers the built-ins with only a header target (`set_cwd`, `wait`, `job_cancel`, `enter_mode`, `yield`, `todo` without phases), MCP and plugin tools, and tools outside the built-in table: `web_search`, `fetch`, `propose_plan` (`mu-tools/src/tools/mod.rs:363-491`, `:579-580`).
- A `bash` call with `pty: true` is a `Pty` block (1.2), with the facts of `Bash` and its terminal.
- `diff` is the parsed rows of 3.4. `background`, `timeout` and the footer facts come from `BashMeta` and the args (`blocks.rs:342-349`, `:352-371`, `:411-414`, `:488-491`).

### 3.2 Classification

- **Two phases.** `ToolKind::from_call(name, builtin, args)` runs when a call starts and on each streaming update. `from_result(kind, output)` runs at `ToolEnd` and adds what only the result knows: diff, meta, counts, answers, verdict. The split already exists: the header comes from args, and the path is refined from `ToolMeta::File` once the result arrives (`blocks.rs:161-166`).
- **Classified by name and origin.** A call takes a built-in kind only when the agent says it runs the built-in tool of that name. The agent sets `builtin` on `ToolCallStart` and `ToolStart` from the built-in table (`crates/mu-tools/src/tools/mod.rs:363-491`). A plugin or MCP tool with a built-in's name, and an unknown name, is `Other`. Both events carry the flag from the observer wire bump (gui.md, "Order after that", step 1). A stored call keeps it in its `ToolCall` block (`message.rs:20-24`), so replay matches live (5.5); a session written before that classifies by name.
- **Partial args are normal.** Streaming args come from `Partial::value()` (`crates/mu-tui/src/chat/partial_json.rs:185-205`), which completes a truncated prefix. Every field `from_call` reads is optional. A chart is typed only when its args are complete; while streaming, a chart shows its header only (`blocks.rs:859-864`).
- **One name switch.** Dispatch by name becomes one `match` in mu-front. Today it is spread over `tool_result`, `tool_live` and `tool_streaming` (`blocks.rs:484`, `:699`, `:854`) and `summary` (`blocks.rs:161`).
- **Streaming bodies** come from the partial args: `write` shows the content tail, `STREAM_TAIL` lines (`blocks.rs:866`); `edit` shows its input lines in the roles of `blocks.rs:872-882`; `bash` shows an empty box with the command (`blocks.rs:855-856`).
- **Live output** is kept whole in the model, up to a size cap: a constant in mu-front, as the caps of 5.7 are. Past the cap the model keeps the tail. The TUI lays out only the tail, its last `TAIL_MAX` complete lines and the partial line (`agent_view.rs:330-343`; `TAIL_MAX` at `agent_view.rs:35`), as today. A finished call keeps its whole output in `ToolOutput.text` (`tool.rs:87-88`), and layout cuts it.

### 3.3 What each kind reads today

| Kind | Facts | Read from | Where |
|---|---|---|---|
| Read | path | `ToolMeta::File` (`tool.rs:28-32`, `:62-66`) | `blocks.rs:161-166` |
| Read | line count | `ToolMeta` (3.2); text: the lines after the header, for older sessions | `blocks.rs:556` |
| Read | image | `ToolMeta` (3.2); text prefix `Image: `, for older sessions | `blocks.rs:554` |
| Write, Edit | path | meta, else args (edit's `[path#tag]` first line) | `blocks.rs:161-176` |
| Write, Edit | diff; `+` and `-` counts | `display` (`tool.rs:91`) | `blocks.rs:520-523`; `diffview.rs:207-211` |
| Write | plan flag | `FileMeta.plan` | `blocks.rs:515` |
| Bash | command | args | `blocks.rs:387` |
| Bash | output | text up to `BashMeta.output_end` | `blocks.rs:494-497` |
| Bash | footer: artifact, wall time, exit, timed out, cancelled | `BashMeta` | `blocks.rs:352-371`, `:450-456` |
| Bash | background job | `BashMeta.background` | `blocks.rs:488-491` |
| Bash | timeout | args (`timeout`) | `blocks.rs:342-349` |
| Grep, Glob | counts | `ToolMeta` (3.2); text lines, for older sessions | `blocks.rs:560-561` |
| Todo | op; phases | args (op); `details.phases` (the `Todo` block, 1.2) | `blocks.rs:586-593`, `:603` |
| Ask | questions | args | `blocks.rs:645-650` |
| Ask | answers | `ToolMeta` (3.2); text: `id: answer` lines after `User answers:`, for older sessions | `blocks.rs:681-696`; `mu-tools/src/tools/ask.rs:133-134` |
| Chart | chart | args, through `chart::parse` | `blocks.rs:569` |
| Review | verdict | `ToolMeta` (3.2); text prefix `## Review: NEEDS FIXES`, for older sessions | `blocks.rs:563` |
| Review | body | text, as markdown | `blocks.rs:564` |
| Task | text | text | `blocks.rs:583-585` |

The facts marked `ToolMeta` are recorded by the tool that produces them (`tool.rs:24-25`), as new `ToolMeta` variants, and stored under `muMeta` (`tool.rs:102`), so a resumed session has them. The text parse is kept as the fallback for sessions written before this change.

### 3.4 Diffs

- **Parsed in mu-front.** `display` is read into rows: context, added, removed, gap and note rows, from either omp-edit's numbered rows or a unified diff (`crates/mu-tui/src/text/diffview.rs:1-3`, `:13-31`, `:47-105`). Each row has its kind, number and text, with the changed span of a modified line (`diffview.rs:134-189`). Counts come from the rows (`diffview.rs:211`).
- **Layout in the TUI:** the gutter, the bands, and the cut at `DIFF_CUT` (`diffview.rs:11`, `:264-266`). Highlighting of the rows is done in mu-front as `Syn*` spans (6.1).

### 3.5 Moves from `mu_tools` to `mu-base`

The owner decision says what the TUI takes from `mu_tools` for rendering moves to `mu-base`. These are the items, by current path:

| Item | Current path | Consumers today | Stays in mu-tools |
|---|---|---|---|
| `summary(name, args)` | `crates/mu-tools/src/tools/mod.rs:524-548` | `blocks.rs:177` | nothing; mu-tools calls it through mu-base |
| `todo::Status`, `Task`, `Phase` | `crates/mu-tools/src/tools/todo.rs:6-28` | `agent_view.rs:27`, `:566-570`; `blocks.rs:602-603`; `app/slash.rs:15` | `apply`, `targets`, the tool schema |
| `chart::Kind` | `crates/mu-tools/src/tools/chart.rs:17-25` | `text/chart.rs:20` (`spec::Kind`) | the schema, `description`, the call path |
| `chart::Args`, `Series`, `Chart` | `chart.rs:58-87` | `blocks.rs:569`; `text/chart.rs:169`, `:256` | |
| `chart::resolve`, `parse` | `chart.rs:135-202`, `:205-208` | `blocks.rs:569` | |
| `Chart::summary` | `chart.rs:225` | none in the TUI | stays: it is the text the model sees |

Already in `mu-base`, so nothing moves: `ToolMeta`, `BashMeta`, `FileMeta`, `FileChange` and `ToolOutput` (`crates/mu-base/src/tool.rs:26-158`).

## 4. The reveal

- **State** (mu-front `Reveal`): for each open stream (`Stream`, `transcript.rs:51-52`), its full text and a reveal cursor in characters. The unrevealed count is the text after the cursor (`transcript.rs:53-54`). The `smooth` flag (`transcript.rs:50`). The constants are `REVEAL_MIN_STEP` 3 and `REVEAL_CATCHUP_FRAMES` 8 (`transcript.rs:11-12`).
- **Step.** Each step moves a cursor on by `max(ceil(backlog / 8), 3)` characters (`transcript.rs:22-24`, `:199-217`).
- **Pacing** is by time, at the TUI's current rate: one step per `FRAME` (33 ms, `crates/mu-tui/src/app/mod.rs:74`). A tick runs the steps that the time since the last tick covers, so the frame rate no longer sets the speed. The app ticks the reveal from its frame loop, where the TUI calls `advance_reveal` today (`app/mod.rs:662-663`).
- **Flush.** An event that is not in the no-flush list moves every cursor to the end first (`agent_view.rs:236-253`; `transcript.rs:192-197`). The no-flush events are text, thinking, call deltas, tool output, status, thinking level, permission mode, cwd, jobs, todo, turn start, retry and child entries (`agent_view.rs:237-250`).
- **Reset.** A retry drops the unrevealed text and the stream state (`transcript.rs:255-263`). `Replay(true)` builds a new view (`agent_view.rs:258-262`).
- **Interface.** The UIs read blocks and two calls:
  - `Conversation::tick()` runs the steps that are due. The frame loop calls it before drawing, where `advance_reveal` is called today (`crates/mu-tui/src/app/mod.rs:662-663`).
  - `Conversation::revealing() -> bool` is true while unrevealed text is left. The frame loop keeps drawing while it is (`app/mod.rs:700`; `transcript.rs:86-88`).
- **What the blocks hold.** The model holds the full text and the cursor (decided), and both UIs draw what the reveal has shown. A block holds the revealed text; unrevealed text is in no block. `/copy` and quoting read revealed text, which is all of a block once it closes, because `BlockEnd` moves the cursors to the end first (`agent_view.rs:236-253`; `transcript.rs:229-235`).
- **`smooth`** is set by the constructor (`transcript.rs:60-63`; `agent_view.rs:176-178`). It is the setting `[display] smooth_streaming` (6.3).

## 5. The reducer

### 5.1 Input and output

- **Shape.** `Conversation::apply(input) -> Update`, where `Update { changes: Vec<Change>, effects: Vec<Effect> }`.
- **Inputs:**
  - `Event(AgentEvent)`;
  - `Request { id, kind, payload }`, from `AgentEvent::Ask`, `Approve`, `WebSetup`, `Review` and `PtyOpen`, or from the matching `WireEvent`s (`wire.rs:68-87`);
  - `Local(LocalInput)`: client notices and host results (5.6).
- **Serialisable.** Every `AgentEvent` except the five variants that carry an in-process reply handle (`events.rs:555-556`, `:605-611`, `:657-661`, `:663-667`, `:670-673`, `:674-678`). Those reach the model as `Request`s; the reply stays with the transport. Dropping a reply denies the request (`events.rs:662`), so the model never drops one on replay (`catchup.rs:3-4`).
- **Changes:**
  - `Opened { id }`, `Changed { id }` (content or state; bumps the block's generation), `Closed { id }`, `Reset`, `Requests`, `Session`.
  - Changes come in the order they happen. Closed blocks are printed in close order, which is the commit order of today: `commit` is called at close in `agent_view.rs:397`, `:509` and `:671`.
- **Batching.** The app may batch updates per frame. The TUI applies them in the loop that draws (`crates/mu-tui/src/app/mod.rs:519-547`).

### 5.2 Event dispositions

Every `AgentEvent` variant (`events.rs:557-704`):

| Event | Disposition | Today |
|---|---|---|
| `Replay(true)` | `Reset`; every block dropped, client notices too (5.6); effect `ClearScreen` | `agent_view.rs:258-263` |
| `Replay(false)` | `caught_up` cleared; effects are suppressed while it is set | `agent_view.rs:264`; `src/run/attach.rs:273-275` |
| `TurnMark { leaf }` | turn record; used by catch-up only | ignored `agent_view.rs:257`; `catchup.rs:80-111` |
| `TurnStart` | turn record opened; `WokenBell::on_turn_start` | `agent_view.rs:265-269` |
| `Woken` | turn record `woken`; a `Woken` block with its flags (1.2); bell policy | `agent_view.rs:270` (bell only) |
| `UserPrompt { text, images, command }` (1.4) | `User` block | `agent_view.rs:271-276` |
| `Text`, `Thinking` | pushed to the reveal (4) | `agent_view.rs:277-281` |
| `ThinkingLevel`, `PermissionMode`, `Status` | session state | `agent_view.rs:438-440` |
| `Cwd(path)` | state; effect `CwdChanged` | `agent_view.rs:256`, `:617-636` |
| `BlockEnd` | closes the open `Prose`; derived state (5.7) | `agent_view.rs:292-296` |
| `ToolCallStart`, `ToolCallDelta` | `Call` in `Streaming`; args updated; `ToolCallStart` carries `builtin` (3.2) | `agent_view.rs:282-291` |
| `ToolStart` | `Call` to `Running`; a `bash` call with `pty: true` is a `Pty` block (1.2); carries `builtin` (3.2) | `agent_view.rs:297-313` |
| `ToolOutput` | live output; pty chunks go to the `Pty` block's raw output (1.2) | `agent_view.rs:330-343` |
| `PtyOpen`, `PtyWaiting` | `PtyOpen` gives the `Pty` block its reply handles (effect `Pty`, 5.4); `PtyWaiting` sets its waiting state | `agent_view.rs:314-329` |
| `ToolEnd` | `Call` to `Done` with its result | `agent_view.rs:344-355`, `:502-510` |
| `ToolSkipped { id }` | dropped, as today (notes, 1.2) | `agent_view.rs:467`; `events.rs:620-624` |
| `Todo` | the `Todo` block (1.2): its list is replaced | `agent_view.rs:441` |
| `Retry` | `Retry` block; streaming state reset | `agent_view.rs:356-364` |
| `Notice`, `Error` | `Notice` or `Error` block | `agent_view.rs:365-366` |
| `Compacting`, `Compacted` | `Compaction` block | `agent_view.rs:367-371` |
| `ChildEntry` | feeds the `Conversation` of the child named by `file` (`events.rs:638-641`), live; the parent's ignores it. Past history: 5.5 | ignored today, `agent_view.rs:250`, `:467` |
| `Jobs(snapshot)` | job state; each newly finished job gives one `JobResult` | `agent_view.rs:372-405` |
| `JobsDelivered(ids)` | `Notice` | `agent_view.rs:411-413` |
| `JobOutput` | job output state; `Session` change | `agent_view.rs:407-410` |
| `Ask`, `Approve`, `WebSetup`, `Review` | `Requests`; attention policy; `Review` also hands out the plan file | `agent_view.rs:414-432` |
| `PlanParked` | `ParkedPlan` block | `agent_view.rs:433-435` |
| `PlanList`, `RewindPoints` | effect to the panels; data kept in state | `agent_view.rs:436-437` |
| `Queue`, `QueuePopped`, `QueuedDropped` | queue state; effects `Restore` and `Popped` | `agent_view.rs:462-464` |
| `TurnEnd { aborted }` | turn record closed; `[aborted]` notice; bell policy; a request whose reply is gone leaves the queue | `agent_view.rs:442-461`, `:721-729` |
| `TurnFailed` | turn record `failed`; no block, as today (notes, 1.2) | ignored `agent_view.rs:465-468` |
| `Exit` | UI | `agent_view.rs:465`; `app/mod.rs:530-531` |

### 5.3 Requests

- **Queue.** A request waits in the queue from its event until it is answered or its turn ends (`pickers.rs:86-98`; `agent_view.rs:721-729`). Dialogs open one at a time, and the rest wait in order (`pickers.rs:102-112`).
- **Answers** go out through the reply the transport holds. An answer from another connection closes the dialog through `Pending` (`wire.rs:91-95`; `catchup.rs:175`).
- **No block today.** An approval leaves no transcript line: no commit follows the approval (`pickers.rs:86-111` and the approval state in `widgets/overlay.rs`). An `ask` leaves its answers in its tool result (`crates/mu-tools/src/tools/ask.rs:133-134`), which the `Ask` kind shows (3.3).
- **`Answered`** is the line of wireframes 3a ("answered on devbox") for approvals and asks. The agent sends `WireEvent::Answered { id, host, answer }` to every connection when it accepts the first answer to request `id`. `host` is the answering connection's host from its hello (`wire.rs:113-115`); `answer` is one line of text that the agent writes. The other connections close the dialog on it, as `Pending` does for catch-up (`wire.rs:91-95`). The block takes its request kind and summary from the request it opened. Both UIs print it for every answer, the connection's own and other connections' (owner). This changes the TUI: an approval answered in it leaves no line today (the bullet above).

### 5.4 Effects (UI side)

What the reducer leaves for the UI, and where each thing goes:

| Effect | What it is today | Goes to |
|---|---|---|
| `Notify(kind)` | terminal bell or OS notice | policy in mu-front (`WokenBell`, `crates/mu-tui/src/term/bell.rs:8-43`; `[bell]` at `agent_view.rs:17`, `:454`, `:497`); delivery in the UI (`app/mod.rs:612-620`). Suppression while catching up (`agent_view.rs:676-678`) moves into the policy |
| `CwdChanged(path)` | host reload of the context (`agent_view.rs:617-636`) | a host call in mu-front; its result is a `Local` input |
| `ClearScreen` | `Replay(true)` (`agent_view.rs:262`) | UI: clears the terminal (`crates/mu-tui/src/render.rs:223-229`) |
| `Ask`, `Approve`, `Review`, `WebSetup` | open a dialog (`agent_view.rs:414-432`) | request queue in mu-front (`pickers.rs:61-123`); dialog drawn by the UI |
| `PlanList`, `RewindPoints` | open a picker | UI panel from model data |
| `SubagentCost(row)` | host read of a finished subagent's session (`agent_view.rs:703-710`) | host call in mu-front; the result changes its `JobResult` (`agent_view.rs:668-672`) |
| `ImageBytes(image)` | bytes of an older image, asked for when its block is shown (1.4) | host call in mu-front; the result is a `Local` input that fills the block |
| `JobsChanged`, `JobOutput` | refresh the jobs panel (`agent_view.rs:711-720`) | UI, from the `Session` change |
| `TurnEnded { aborted }` | delivers prompts scheduled for turn end (`agent_view.rs:727-728`) | UI scheduling |
| `Restore`, `Popped` | queued input back to the composer (`agent_view.rs:730-736`) | composer actions in the shared crate (gui.md) |
| `Pty` | input channel and size reply of the `Pty` block's `PtyOpen` (`events.rs:605-611`); the embedded terminal today (`crates/mu-tui/src/panels/ptyview.rs`) | UI: each UI keeps its own screen state, the TUI in `ptyview.rs`, the app in `alacritty_terminal` |

### 5.5 Catch-up, Replay and stored history

- **Attach.** The agent sends stored history up to the turn in progress, then the turn's log, the latest states, the requests still waiting and `CaughtUp` (`src/run/serve.rs:349-393`; `crates/mu-base/src/catchup.rs:166-179`). The client sees `Replay(true)` before it and `Replay(false)` at `CaughtUp` (`src/run/attach.rs:260`, `:273-275`). All of it goes through `apply`. The images of the turn in progress come in full; older ones come as metadata (1.4).
- **Resume in the same process.** `replay_history` emits `history_events` for a resumed session (`crates/mu-agent/src/agent/session.rs:131-137`).
- **A subagent's own transcript.** `session_view.rs` builds lines from `history_events` (`crates/mu-tui/src/panels/session_view.rs:15-44`). That is how past history is read. Live entries come from `ChildEntry` (5.2), into the same child `Conversation`.
- **Stored history** (`crates/mu-base/src/message.rs:361-402`) has no `TurnStart` or `TurnEnd`. Its blocks close on `BlockEnd`, on `ToolEnd` and at the next block. The same reducer serves it.
- **Divergences.** The live form wins, and stored history is changed to match (decided). Each divergence, its live form and the stored change:
  - An injected user message. Live, a finished job's result reaches the model as a `<system-notice>` user message, and the UI sees `JobsDelivered` (`agent/inbox.rs:34-35`) and a notice per match (`inbox.rs:27`). Stored, the message becomes a `UserPrompt` (`message.rs:371-372`), and `is_injected` (`message.rs:159-164`) is not consulted there. Stored history changes: an injected message replays as `JobsDelivered`, with the job ids read from its text (`jobs::notice` names them, `crates/mu-tools/src/jobs.rs:1127-1143`), and a matches message replays as the match notices. It is not a `UserPrompt`.
  - A `<mu-notify>` message. Live, it is a `Notice`, `mu notify from <name>: <text>` (`crates/mu-agent/src/agent/loop_tests.rs:904`). Stored, it is a user message and so a `UserPrompt`. Stored history changes: it replays as that `Notice`, read from its `from` and its body.
  - A stored diff over 64 KiB is not kept (`crates/mu-base/src/tool.rs:103-104`, `:144-149`), so its replay shows the text, not the diff. Stored history changes: the cap goes, and a replay shows the diff. Session files grow with it.
  - Thinking is replayed only when it is not blank (`message.rs:377`). Live, a hidden thinking block leaves `◇ Thought for Ns` (`transcript.rs:115-117`; `blocks.rs:828`). Stored history changes: a stored thinking block records its duration (`message.rs:14-19` has none), and a blank one replays as a `Thinking` block with it.
  - `session_view.rs` draws `◇ thinking` (`:27`), where live draws `◇ Thought for Ns`. Its markdown is not linked (`:25`), where live prose is (`markdown.rs:49`). Its notices are plain dim lines (`:28`). The view becomes a `Conversation` (8, step 10) and shows the live forms.

### 5.6 Client-local notices and host results

- **Today.** `App::notice` and `App::error` write straight into the transcript (`crates/mu-tui/src/app/mod.rs:588-599`). That is the same `AgentView` that `Replay(true)` rebuilds (`agent_view.rs:258-262`), so these lines are dropped on replay. The call sites are 305 lines in `crates/mu-tui/src/app` that match `.notice(` or `.error(`, tests included.
- **In the model.** `Conversation::local` makes `Origin::Client` blocks. `Replay(true)` drops them, as the TUI does (`agent_view.rs:258-262`).
- **Host results** that become transcript text come back as `Local` inputs: the cwd notice (`agent_view.rs:626-634`) and the subagent cost (`agent_view.rs:703-710`).

### 5.7 Derived state the model keeps

These are pure over events and move with the reducer. Their caps become constants in mu-front. `recent_files` and the `/copy` stores are per conversation: each `Conversation` holds its own.

- `recent_files`, from prose and tool metadata (`agent_view.rs:293`, `:443`, `:503-505`; `crates/mu-tui/src/app/open.rs:42-88`).
- `bash_cmds` for `/copy`, capped at `BASH_CMDS_MAX` (`agent_view.rs:38`, `:300-304`).
- `replies` for `/copy`, capped at `REPLIES_KEPT` (`transcript.rs:14`, `:229-235`). A reply is the text of its `Prose` blocks, joined.
- `jobs_committed`, which finished jobs already have a `JobResult` (`agent_view.rs:139`, `:374-398`).

## 6. Roles, time and fold as data

### 6.1 Roles instead of `ContentStyle`

- **Span.** `Span { text, style: Style, link: Option<Url> }` in mu-front, where `Style { role, bold, italic, dim, strike, underline }`. Today a span carries a crossterm `ContentStyle` (`text/line.rs:8-17`). The TUI converts a `Style` to a `ContentStyle` at layout.
- **Roles name content.** The role says what the text is, and the palette picks the colour in each UI. The table maps today's uses:

| Use today | Where | Role |
|---|---|---|
| tool name; header target | `blocks.rs:156`, `:193` | `Tool` |
| fact separators; fact labels (`Err` for exit and timeout, else `Faint`) | `blocks.rs:333-335`, `:322` | `Line`; `Faint` / `Err` |
| bash `$` prefix | `blocks.rs:388`, `:393` | `Faint` |
| bash command | `blocks.rs:393` | `Command` (today `Accent`) |
| bash output | `blocks.rs:408` | `Muted` |
| card border by tone | `blocks.rs:205-212` | `Border` with `Pending`, `Success` or `Error` |
| card fill | `blocks.rs:215-218` | `Surface` (a fill, not text) |
| diff added and removed rows and their changed spans | `diffview.rs:238-242`, `:250`, `:194-197` | `Added`, `Removed`, and their span variants (sketch `add_line`, `add_span`, `del_line`, `del_span`, `sketch/gui/src/theme.rs:248-252`) |
| diff context | `diffview.rs:239`, `:257` | `Faint`, `Muted` |
| thinking text and marker | `blocks.rs:824`, `:829`, `:840` | `Thinking` (italic is a style flag) |
| errors: first line, then rest | `blocks.rs:475`; `agent_view.rs:756` | `Err`, then `Muted` |
| warnings; retry line | `agent_view.rs:554`, `:559` | `Warn` |
| subagent cost | `blocks.rs:769` | `Cost`; today `SynType`, a syntax role |
| inline code | `markdown.rs:372` | `Code`; today `Strong` |
| user prompt text | `blocks.rs:63` | `Strong` |
| link text | `markdown.rs:393` | `Link`; today `Literal` |
| heading; its `#` prefix | `markdown.rs:20-24`; `:274-276` | `Heading`; `Faint` |
| list markers | `markdown.rs:430-455` | `Marker`; today `Literal` |
| quote bar | `markdown.rs:288` | `Line` |
| focused job row | `blocks.rs:785` | `Selected` |
| todo marks | `blocks.rs:622-628` | `Ok`, `Warn`, `Faint`, `Err`, `Muted` |
| syntax tokens | `text/highlight.rs:14` (used at `markdown.rs:604`, `diffview.rs:121`) | `Syn*`; mu-front makes the spans (3.4) |

- **Palette.** The palette's defaults and parsing move to mu-front (`crates/mu-tui/src/theme.rs:83-107` for the defaults, `:138-199` for parsing). The TUI maps each content role to its own `Role`, and the colour of that `Role` stays in the TUI. The terminal probe stays in mu-tui (`theme.rs:251-252`).
- **Naming.** The content roles above live in mu-front. The TUI maps them to its own `Role` (`theme.rs:36-62`), which names colours by use (`Literal`, `Tool`, `Thinking`). The TUI keeps that name; renaming it comes later.

### 6.2 Time

- **Clocks.** Local durations use `Instant`; reported ones use `SystemTime`. `Timing` holds the local `Instant` of a duration measured here, and the agent's reported figures: `BashMeta.wall_secs` (`tool.rs:41`) and a subagent's `started` and `ended` (`events.rs:520-522`, `SystemTime`).
- **Formatting is layout.** `◇ Thought for 14s` (`blocks.rs:828`), `run_time` (`blocks.rs:426-428`), `wait_text` (`events.rs:10-22`), `retry_notice` (`events.rs:25-27`) and the countdown text (`agent_view.rs:557-558`).
- **Wrong today.** Job run time is taken from `SystemTime::now()` when the row is built (`agent_view.rs:392`; `blocks.rs:454`). As data, the end is stored when the job ends: as the reported `ended` where the agent gives one, otherwise as the `Instant` taken when the finish is seen.

### 6.3 Fold and thinking visibility

- **`Fold`** is `Folded` or `Expanded` on each block, and each block folds on its own. `Conversation.default_fold` is the default for blocks opened later.
- **Today.** Ctrl+O sets `agent.expanded` (`crates/mu-tui/src/app/keys.rs:315`). The flag is read when a tool result is committed (`agent_view.rs:506`) and for live job rows (`agent_view.rs:543-551`). Printed output is not redrawn.
- **Ctrl+T** sets `show_thinking` (`keys.rs:311-314`; `transcript.rs:265-271`). Thinking that was printed stays as printed.
- **Global keys.** Ctrl+O sets the fold default and refolds every block. Ctrl+T sets the thinking default and refolds every thinking block. The TUI can refold only the blocks it has not printed; printed scrollback keeps its form, as today.
- **Scope.** Fold is per block in the model, so every UI of the process shows the same fold; no view keeps its own.
- **Cut lengths** are layout constants: `blocks.rs:14-21`, `:791`; `agent_view.rs:35`, `:38`, `:41`; `diffview.rs:11`; `blocks.rs:19`. The model stores full text and layout cuts it. Today the cut happens in the builder (`blocks.rs:460-468`). The cuts are settings (below).
- **Settings.** Cut lengths, the fold default, `smooth` and the thinking default are settings. They sit in `[display]` of `config.toml` (`docs/config.md`) and are edited in the Settings window (gui.md, "Layout and rendering"). The keys:
  - the fold default: a new `[display]` boolean, folded or expanded;
  - `smooth_streaming`: `[display]`, a boolean. The name is the one omp's `display.smoothStreaming` has (`crates/mu-base/src/config/mod.rs:85-93`). Unset, it follows omp, as `hide_thinking_block` does (`docs/config.md:55`);
  - the thinking default: the existing `[display] hide_thinking_block` (`docs/config.md:55`), no new key;
  - one `[display]` integer for each cut, named after what it cuts (`blocks.rs:14-21`, `:791`, `:19`; `agent_view.rs:35`, `:38`, `:41`; `diffview.rs:11`).

## 7. How the TUI keeps its behaviour

- **Layout on close.** The TUI takes `Closed { id }` changes in order, lays the block out at the current width, and appends its lines to the print queue (`transcript.rs:29-31`, `:80-83`). `render.rs` prints the queue into scrollback (`render.rs:112-219`). This replaces the `commit` calls (`agent_view.rs:275`, `:361`, `:397`, `:509`, `:671`).
- **Open blocks are laid out each frame** into the viewport. Their layout is cached by `(BlockId, generation, width)`, which replaces the width-keyed cache of `transcript.rs:26-27` and `:274-285`. Running calls, running jobs, the todo block (HUD only, 1.2), the queue bar and the status line stay viewport code (`agent_view.rs:514-582`). A `Pty` block is laid out the same way while it runs.
- **Scrollback stays append-only.** Committed lines are not re-wrapped (`render.rs:1-5`), so a block printed at one width keeps its wrapping after a resize. This is a TUI property. The app reflows (gui.md).
- **Spacing is a rule of each UI.** A block declares no gap. Today the blank rows come from the reducer and the builders: after a prompt (`agent_view.rs:272-274`), after a tool result (`agent_view.rs:507-509`), after a thinking block (`transcript.rs:109-111`), after prose (`transcript.rs:236-238`). The TUI layout keeps one gap rule per kind, and the reducer and builders no longer add blank rows; the app sets its own rule.
- **No updates after close in the TUI.** A fact that arrives later is a new block. A finished background job is a `JobResult`, and the call block printed earlier stays as it was. The cost wait is kept before close (`agent_view.rs:378-383`), so a subagent row is printed once, with its cost, as today.
- **Viewport-only in the TUI:** the retry countdown (`agent_view.rs:556-559`), running jobs (`agent_view.rs:533-552`) and the pty (`agent_view.rs:514-525`). They become blocks when they close.
- **Per file in the TUI:**
  - `app/agent_view.rs`: the reducer and `Effect` move out. What stays: viewport rows, pty, spinner, HUD, job focus, and the hookup to the print queue.
  - `chat/transcript.rs`: reveal and block state move. What stays: the print queue and the live layout cache.
  - `chat/blocks.rs`: classification moves. The builders become layout functions of `(&Block, width, theme)`, one per kind.
  - `chat/partial_json.rs`: moves to mu-front.
  - `text/markdown.rs`: parsing moves. The layout keeps the rendering of 2.4.
  - `text/diffview.rs`: parsing moves (3.4). The layout keeps the rows.
  - `text/chart.rs`: reads the moved chart types (3.5).
  - `panels/session_view.rs`: becomes a `Conversation` fed by `history_events` and by `ChildEntry`, laid out by the same layout.
  - `app/open.rs:42-88`: the `note_*` functions move with `recent_files`.
  - `term/bell.rs`: moves, as policy.
  - `theme.rs`: the palette moves. `ContentStyle` is made at layout.

## 8. Migration

Each step leaves the TUI working with its tests passing. Behaviour changes only where this doc says so: the TUI's `Answered` line (step 8, 5.3).

1. **Pin current output.** Add characterisation tests for `AgentView::on_event` on recorded event sequences. Include the cases the TUI drops today: `ToolSkipped`, `TurnFailed`, `ChildEntry`, and a subagent cost read. The existing tests are `agent_view.rs:759` on, `blocks.rs:893` on, `transcript.rs:298` on and `session_view.rs:46` on.
2. **Move the `mu_tools` items to `mu-base`** (3.5). Re-export them from `mu_tools` under the old paths, so the callers compile unchanged.
3. **Create `mu-front`,** depending on `mu-base` only. Move the pure parts: `partial_json.rs`, the markdown parse helpers (2.2, 2.3), the diff parse (3.4) and `Reveal` (section 4). The TUI calls them.
4. **Tree.** mu-front builds the `Tree`. `text/markdown.rs` becomes the layout of it, with the rendering of 2.4 and the same output.
5. **Reveal.** `Transcript` calls `Reveal::tick` where `advance_reveal` is called (`app/mod.rs:663`).
6. **Typed tools.** `ToolKind`, with `from_call` and `from_result`, in mu-front. `tool_result`, `tool_live` and `tool_streaming` match on it. One tool per commit, starting with bash, then write and edit, read, grep and glob, todo, ask, chart, review, task and `Other`.
7. **Conversation.** `Conversation::apply` with `Change` output. `AgentView::on_event` calls it and lays out `Closed` blocks. Effects stay in the TUI for what is UI-only. This is the cut-over, with no behaviour change.
8. **Requests and bell.** The dialog queue (`pickers.rs:61-123`, and the approval and ask state) and `WokenBell` move to mu-front. `Effect` shrinks to what is UI-only. The TUI starts printing an `Answered` line for every answer (5.3); this is the only behaviour change in the step.
9. **Client notices.** `App::notice` and `App::error` become `Conversation::local`. Replay drops them (5.6).
10. **`session_view`.** A `Conversation` over `history_events`. Its own builder goes. This step makes the view show the live forms of 5.5, and it takes `ChildEntry` live (5.2).
11. **Roles.** `Style` in the layout; palette in mu-front; `ContentStyle` leaves block code.
12. **App transcript (milestone 1).** The app lays out the same blocks with GPUI, reflows them, folds them, and gives the cursor of wireframes 2c. It needs steps 3, 7 and 8, and the attach driver move that gui.md lists.

The configuration UI is not planned here. The settings the model reads (cut lengths, fold default, `smooth_streaming`, thinking default, bell; 6.3) are config keys that come with the Settings window (gui.md, "Order after that", step 4), not with these steps.

## 9. Open

Nothing is open.
