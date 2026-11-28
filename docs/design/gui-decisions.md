# Desktop app: decisions by the owner

Only what the owner said or chose, in their words where there are words. No values, rationale or implementation from the agent. Where the sketch or the other design docs disagree with this file, this file wins and they are wrong. What is not decided is under [Open](#open), without proposals.

Source tags: **S** = said or chose in the session of 2026-11-28. **E** = from earlier sessions, taken from the agent's own summary of them and not re-confirmed; check with the owner before relying on it.

## How the work is done

- **Visual design is not the agent's call.** "Please do not use your own judgement for visual design decisions. Use me." (S)
- **Apple's Human Interface Guidelines are the visual reference,** not the TUI or another editor. "inspiration should be taken from apple's design guidelines rather than the tui or some other random editor." (S)
- **The TUI is the reference for behaviour only.** "The only reason I pointed towards the TUI is because another agent was inventing problems that we're already solved by the tui." (S) Earlier: "When in doubt, the way the tui works is how the gui should work." (S)
- **Sizes are derived, not voted on.** The question is not how many text sizes there should be but how many the UI needs, and they are not decided "based on nothing". Lists of numbers to pick from are useless. (S)
- **The audit of the sketch is agreed** ([gui-sketch-audit.md](gui-sketch-audit.md)): its findings and its rework order, except that layers may alternate. (S)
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
- **The element that takes the keys gets a focus ring (the dock or the composer), and the tile keeps its own ring as well.** (S)
- **The composer recedes while a request waits:** it looks inactive, with no caret and no ring, so only one input on screen looks live. (S)
- **Chosen with it:** an unfocused tile's request shows its selected row in grey and its default button without accent, as macOS draws controls in an inactive window. (S)

### Diffs
- **Whole-line added and removed backgrounds, plus a stronger background on the changed part of a line** (as Delta does). (S) This replaces the earlier "coloured text only" (E).

### Layout and interaction (all E)
- Emacs-like keys.
- Panels separated by hairlines.
- Focus shown by a ring, with the other tiles dimmed.
- The request dock raised; the composer a card.
- Larger and softer type; depth tuned per theme.
- A lone session tile has a maximum width proportional to the window width, and its content fills the tile.

## Open

None of these has a decision; do not treat anything in the code as one.

- **The actual sizes:** text sizes, spacing, control and row heights, corner radii. The owner has said they must be derived from what the UI needs and from a real reference, not from the agent's taste. The reference is now Apple's HIG (above); the values taken from it are not yet confirmed.
- **Which colours the layers are:** that they must be clearly differentiated is decided (above); which palette keys or values make up the layers, and the foreground hierarchy, are not. "I don't know" was the answer when asked.
- **The composer's layer in light palettes:** in a light palette, a floating surface is the same colour as a focused tile. Which colour the composer takes there is not decided.
- **Primary text colour:** whether plain body text is the palette's `foreground` or `bright_foreground` is not decided. The owner said it was "not even close" and has not said what it should be.
