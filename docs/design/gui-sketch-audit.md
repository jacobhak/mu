# Desktop app: audit of the sketch

A visual audit of the GPUI sketch (`sketch/gui/`) at `5a42602`, agreed by the owner on 2026-11-28. It lists what is wrong and the order to rework it in. Where it leaves a choice open, the choice is the owner's and is listed under [Open](#open); [gui-decisions.md](gui-decisions.md) wins over this file.

How it was looked at: every tab in all four palettes, opened with `MU_SKETCH_TAB` and `MU_SKETCH_PALETTE`, plus the full palette, the agent palette and the floating panel, captured with `screencapture -l` on macOS at 1x. Colours below are sampled from those captures.

## Verdict

The sketch fails for two reasons, not for any single colour or size:

1. **"Do what the TUI does" was applied to drawing, not only to behaviour.** The result is a terminal drawn in pixels: `⟦+4/-0⟧`, `[Image #1 · …]` inside a chip, `$ `, `μ ❯`, `## ` before headings, reverse-video diff spans, `·`-joined hint strings, and about fifteen unicode glyphs from different fallback fonts standing in for icons. It loses what makes a terminal coherent (one grid, one face, one background) and gains nothing a GUI offers. The wireframes ask for the same steps "drawn better"; the sketch kept the drawing too.
2. **"Every box a visible step off its container" became box inside box.** Plan review stacks a tile with its ring, the dock card, the document card, a code card with a header band, option rows with fills, a bordered selected row and bordered key caps. When everything is a card, nothing stands out.

## Against the recorded decisions

These break [gui-decisions.md](gui-decisions.md) and are fixed regardless of the rework.

- **Light palettes have no sunk unfocused tile.** `theme.rs` sets `sunk` to `background` when the palette is light, so focused and unfocused tiles have the same colour (`#eff2f5` in catppuccin-latte, `#fffcf1` in flexoki-light). The decision keeps both the dimming and the sunk background.
- **Boxes share their container's background.**
  - Option rows inside the dock go back to the tile's colour (`#252536` on a `#252536` tile in catppuccin), so they read as holes punched through the dock.
  - The left bar and the focused tile are the same colour (`#252536`).
- **The focus ring's colour is not reserved for focus.** The dock border (`views/request.rs`), the running bash card and the plan card are also `accent_soft`. In the Approval tab both tiles carry an accent outline, so the ring no longer says which tile has focus.
- **Diffs follow neither source.** The decision says coloured text only; the wireframe (2a) says whole-line backgrounds. The sketch draws neither: it reverses the changed character range (`views/diff.rs`), and those saturated slabs are the loudest thing on screen in every palette. The decision and the wireframe disagree with each other as well (see [Open](#open)).

## Bugs

- **Composer tab:**
  - The `/` menu is positioned over the queue rows and hides them; only "shift+↑ edit" shows.
  - The menu is open while the input holds "run the attach tests again", a state that cannot happen.
- **Full palette:**
  - The query "tile spl" still lists `/compact`, an agent, a layout and a view.
  - The "command" kind label overflows its pill into `/compact`.
- **Clipped content:**
  - In the Cockpit's right tile the dock squeezes the transcript to a strip that cuts the user's prompt through its text.
  - Plan review cuts the code block through its glyphs, with no fade, scrollbar or "more" marker.
- **One edit announced twice with different counts:** the row says `Edit docs/design/gui.md +180`, the card under it `⟦+4/-0⟧` with "176 more lines".
- **Table overflow:**
  - In the wide agent list, "agent waiting" runs into the HOST column.
  - In Jobs, `— :3000 :5173` overflows from COST into LAST ACTIVITY.
- **The prompt box** has a left accent border on a rounded box, which curls at both ends.
- **Inline code breaks inside a path** (`docs/` then `design/gui.md` on the next line).

## Critique by area

### Colour

- **Hue is spent on everything, so it means nothing.**
  - The session bar is a rainbow: model pink, mode blue, branch yellow or green, context share yellow, cost green.
  - Tile titles, tool verbs and headings share one pink across three roles.
- **Hue belongs to state.** A terminal has only hue for emphasis; a GUI has weight, size and space. Hue should carry error, warning, needs-you, and added or removed; the rest is neutral.

### State and attention

- **"Needs you" cannot be seen.** The agent list draws a waiting agent with the same green `●` as a running one; the wireframe (5a) gives it `⚑`. The agent palette uses `⚑`, so the two disagree.
- **Dimming hides what matters most.** Unfocused tiles are drawn at 42 % opacity, so a waiting approval in an unfocused tile is the least readable thing on screen. Status colours fade with it, and in the light palettes the dimmed hint text nearly disappears.
- **Four selection marks on one row.** A selected option has a `›` chevron, a bordered number badge, a border and a fill.
- **Three key-hint styles:** boxed caps in the palette, plain text in the dock, boxed digits on options.

### Transcript

- **Tool rows are not muted.** The wireframe asks for one muted line each. The sketch draws a grey filled `●` (it reads as a radio button and is the glyph of the agent status dots), a bold pink verb and a mono path, so a `Read` is louder than the prose answer under it.
- **Thinking has two dimming devices** (italic and faint), and its `⠋` spinner renders as a speck that does not line up with the tool rows' icon column.
- **"Thought for 14s" has no fold affordance:** a `◇` where the wireframe has `▸`.
- **Bash cards:**
  - The header band is darker than the body, so the header recedes and the output comes forward.
  - At rest they show "Wall: 41s" but no exit status; the wireframe has `✓ 0 · 41s`.
- **The "↓ new output" pill** is a solid accent fill centred over the content, the strongest element on screen.
- **The review tile** shows an all-added diff as plain listing text, so a review of changes shows no added colour; its pin is the only colour emoji in the app (`📌`).

### Requests

- **The approval repeats its command three times:** in the title, in the command box, and in option 2.
- **The key-hint line is a wall of text** ("y yes · n no · 1–4 pick · e type a pattern · …") that a palette or cheat sheet should carry.
- **The question does not lead.** "2/3 · Desktop app: How does a connection become an observer?" has the size and weight of the selected option; the wireframe (3b) makes the question the strongest line.
- **The question preview is styled as focused:** an accent title and an accent border that compete with the selected option.
- **"Submit answers" is an option row,** not a button.
- **Plan review:**
  - The dock takes most of the tile, leaving the transcript only the prompt.
  - Action descriptions are right-aligned in mono, though they are prose.
  - The model slider's `◂ ▸` are tiny.

### Composer and session bar

- **A fake caret sits before the placeholder in every tile,** focused or not.
- **`μ ❯` is a terminal prompt** inside a GUI text field.
- **The image chip wraps its label in brackets** inside the chip (`[Image #1 · screenshot.png 212 KB]`), and the prompt's image mark is `[image 1]`.
- **The session bar sits under the composer on no surface,** in small text pressed against the tile's bottom edge.
- **The stop button's red box** runs into the tile's edge and ring.

### Agent list and jobs

- **Each agent takes three lines in the bar,** with age and cost alone on the third, so about nine fit. The RECENT and subagent rows in the same list are one line, so one list has three row shapes.
- **Group headers mix styles:** "NEEDS YOU" in caps beside lowercase paths.
- **The wide tables push their columns to the right edge** and leave the title column mostly empty.
- **The jobs detail pane** has unaligned label and value pairs, a pink "Output" heading, and an empty half-screen under it.

### Shell and overlays

- **Two title rows above the tiles:** the macOS title bar, then the tab bar, then each tile's header. Zed puts its tabs in the title bar.
- **Debug text sits in the tab bar** where real UI goes: "catppuccin · 16/14 · C-x b agents · M-x all".
- **The palette is centred vertically.** Zed, VS Code and Raycast anchor it near the top, so it does not jump as results filter. Its footer ("actions · /commands · agents · layouts") looks like filters but is plain text.
- **The floating panel stacks two headers with the same title,** and its shadow barely lifts it off the scrim.
- **The transcript is top-aligned while the dock sits at the bottom,** leaving a gap of about 250 px on every request screen.

### Glyphs

- **A mix of fallback-font glyphs stands in for icons:** `● ○ ✓ ✗ ⚑ ✎ ◇ ✦ ↻ ⠋ › ❯ ⟦⟧ ◂ ▸ ▾ ⊘` plus `📌`. They have different weights and baselines and do not line up. A GUI wants one icon set.

## Rework, in order

1. **Sort the TUI's conventions into two lists.**
   - Semantics, which stay: steps, rows, keys, order, states.
   - Terminal workarounds, which go: brackets; the `$`, `μ ❯` and `##` markers; reverse video; hue for emphasis; unicode icons; inline hint strings.

   Then go through every view once against the two lists.
2. **Cut the boxes.** Inside a surface, separate things with space and at most one hairline. Rows have no fill except hover and selected. Zed's agent panel and its tool-call cards are the nearest real reference.
3. **Rebuild the layers as one elevation model,** where each level is only lighter or only darker and never alternates. Fix the light palettes' sunk tile.
4. **Restrict hue to state.** Make tool rows muted, and give "needs you" its own glyph everywhere.
5. **Fix the bugs above,** and anchor the transcript to the bottom so the request screens can be judged at all.
6. **One icon set** from a real reference, in place of unicode glyphs.

## Open

These are the owner's choices; the rework needs them but this file does not make them.

- Which palette keys or values make up the elevation levels (item 3).
- How a diff marks a change: coloured text only (the decision) or whole-line backgrounds (the wireframe).
- Whether a request waiting in an unfocused tile is exempt from the dimming.
- Which icon set (item 6).
