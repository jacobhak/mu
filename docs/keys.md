# Key bindings

Every key mu reacts to can be rebound in `~/.mu/config.toml`. A binding is an action in a context:

```toml
[keys.chat]
toggle_thinking = "ctrl+t"             # one chord
model_picker = ["alt+m", "f2"]         # several; the list replaces the defaults
toggle_expanded = []                   # unbound (so is "none")

[keys.editor]
kill_eol = "ctrl+k"
```

Setting an action replaces all of its default chords. Contexts are separate: the same chord may mean different things in `chat` and in `jobs`, because only one of them reads a key at a time. The exception is the composer, where `app`, `chat` and `editor` all see every key; mu warns at start-up when a rebinding puts two of them on one chord (the first one wins). An unknown action, or a chord mu cannot read, is warned about and ignored, and that action keeps its default.

## Chord syntax

Modifiers and one key joined by `+`, case-insensitive: `ctrl+t`, `alt+enter`, `ctrl+shift+up`, `f5`, `?`.

- Modifiers: `ctrl`, `alt` (also `meta`, `opt`), `shift`, `super` (also `cmd`, `win`).
- Keys: a single character, or `enter`, `esc`, `tab`, `backspace`, `delete`, `insert`, `home`, `end`, `pageup`, `pagedown`, `up`, `down`, `left`, `right`, `space`, `plus`, `f1` to `f24`.
- A shifted character is the character: write `K`, not `shift+k`; `ctrl+T` is `ctrl+t`. `shift+tab` is the back-tab key. A symbol with `ctrl`, `alt` or `super` held keeps its `shift`: `ctrl+shift+1` is not `ctrl+1`.
- A sequence is chords pressed one after the other, written with spaces: `ctrl+x o`, `ctrl+x t 2`. The desktop app reads them; the terminal reads single chords only and ignores a sequence. A warning at start-up names a sequence that is another binding's beginning (pressing the shorter one would act first).
- Terminals cannot tell some chords apart: `ctrl+i` is Tab, `ctrl+m` is Enter, `ctrl+[` is Esc, and without the kitty keyboard protocol `shift+enter` and `ctrl+enter` arrive as plain Enter. Bind what your terminal sends.

The defaults below are what mu does without any `[keys]` section.

## app

| Action | Default | |
|---|---|---|
| `quit` | `ctrl+c` | The first press arms the exit and the second leaves, whatever is on screen. |

## chat (the composer)

| Action | Default | |
|---|---|---|
| `queue` | `ctrl+q` | Send the line as a follow-up while a turn runs. |
| `abort` | `esc` | Abort the running turn. Your prompt returns to the composer if the model has produced no text, thinking or tool call and no steering message has been delivered. Clears a masked input. |
| `restart_request` | `f5`, `alt+r` | [Restart the active HTTP model request](usage.md#stalled-model-requests) without stopping the turn. |
| `pop_queue` | `shift+up` | Take the last queued message back into the composer. |
| `cycle_thinking` | `shift+tab` | Next thinking level. |
| `toggle_thinking` | `ctrl+t` | Show or hide thinking blocks. |
| `toggle_expanded` | `ctrl+o` | Expand or collapse tool output. |
| `model_picker` | `alt+m` | |
| `mode_picker` | `alt+shift+m` | The desktop app's permission mode picker. |
| `folder_picker` | `cmd+o`, `ctrl+shift+o` | The desktop app's draft tile folder picker. |
| `host_picker` | `cmd+shift+o`, `ctrl+alt+o` | The desktop app's draft tile host picker. |
| `toggle_todo` | `alt+t` | The desktop app: fold or unfold the todo checklist overlay. |
| `preview_attachment` | `alt+p` | The desktop app: preview the composer's attached image. |
| `toggle_grow` | `ctrl+shift+g` | The desktop app's composer: grow or shrink the field. |
| `edit_external` | `ctrl+g` | Edit the line in `$EDITOR`. |
| `reply` | `ctrl+r` | The reply picker. |
| `browse_transcript` | `ctrl+shift+r` | Desktop: navigate and select transcript rows. |
| `jobs` | `alt+j` | The jobs panel. |
| `job_cancel` | `alt+k` | Cancel the marked job. |
| `job_next`, `job_prev` | `alt+down`, `alt+up` | Mark the next or previous job. |
| `job_mark_cancel` | `k`, `x` | With a job marked: cancel it. |
| `job_unmark` | `esc` | With a job marked: take the mark off. |
| `history_prev`, `history_next` | `up`, `ctrl+p` / `down`, `ctrl+n` | Input history, from the first or last line. |
| `paste_image` | `ctrl+v` | |
| `complete` | `tab` | Take the ghost text or the selected `/` completion. |
| `accept_ghost` | `right` | At the end of the line: take the ghost text. |
| `menu_prev`, `menu_next` | `up`, `ctrl+p` / `down`, `ctrl+n` | Move in the `/` completion menu. |
| `menu_close` | `esc` | |

## editor (every text field)

| Action | Default | |
|---|---|---|
| `submit` | `enter` | Send the line in the composer, accept it in a field. |
| `newline` | `shift+enter`, `alt+enter`, `ctrl+enter`, `ctrl+j` | |
| `left`, `right` | `left`, `ctrl+b` / `right`, `ctrl+f` | |
| `word_left`, `word_right` | `alt+b` / `alt+f` | |
| `home`, `end` | `home`, `ctrl+a` / `end`, `ctrl+e` | |
| `up`, `down` | `up`, `ctrl+p` / `down`, `ctrl+n` | Between lines of the text. |
| `backspace` | `backspace`, `ctrl+h` | |
| `delete` | `delete`, `ctrl+d` | |
| `delete_word_back` | `alt+backspace`, `ctrl+w` | |
| `delete_word_fwd` | `alt+d` | |
| `kill_eol`, `kill_bol` | `ctrl+k` / `ctrl+u` | Cut to the end or start of the line. |
| `yank` | `ctrl+y` | Paste what the last cut took. |

## jobs (the jobs panel)

The list, on both of its tabs (Jobs and Sessions), is context `jobs`:

| Action | Default | |
|---|---|---|
| `close` | `esc`, `q` | Leave the panel. |
| `down`, `up` | `down`, `j`, `ctrl+n` / `up`, `k`, `ctrl+p` | Move the selection. |
| `top`, `bottom` | `home`, `g` / `end`, `G` | |
| `page_down`, `page_up` | `pagedown` / `pageup` | |
| `open` | `enter` | Jobs: open the transcript. Sessions: peek at the session. |
| `open_tab`, `open_split`, `open_replace` | `cmd+enter`, `ctrl+enter` / `alt+enter` / `shift+enter` | Desktop sidebar: open the selected session in a new tab, in a split of the focused tile, or in the focused tile, whatever `[gui] open_session` says (the same as a Cmd-click on macOS or Ctrl-click elsewhere, an Alt-click, a Shift-click). The TUI does not read them. |
| `switch_tab` | `tab`, `shift+tab` | TUI: between Jobs and Sessions. Desktop sidebar: cycle the filter (`Tab`, `Live`, `Project`, `All`). |
| `kill` | `x` | Jobs: cancel the selected running job. |
| `kill_all` | `X` | Jobs: cancel every running job (asks first). |
| `message` | `n` | Sessions: type a message to the selected session, or on another machine's agent through its session source. |
| `stop` | `s` | Sessions: stop the selected session's turn, or on another machine's agent through its session source. |
| `terminate` | `S` | Sessions: terminate the session (asks first), or on another machine's agent through its session source. |
| `archive` | `a` | Desktop sidebar: archive or unarchive the selected session; for one that is working, archive it when it finishes, or cancel that. The TUI does not read it (use `/archive`). |
| `take` | `t` | Sessions: take the session over. |
| `find` | `/` | Sessions: filter the list by a typed text. The desktop app's agent list reads it; the TUI does not yet. |
| `cycle_scope` | `f` | Sessions: cycle the sidebar filter (`All`, `Live`, `Tab`, `Project`). |
| `cycle_group` | `v` | Sessions: cycle the sidebar grouping (`State`, `Project`, `Flat`). |
| `fold` | `z` | Sessions: fold or expand the selected group (or expand "Show more"). |
| `open_port` | `o` | Jobs: forward the job's listening ports and open the first in the browser. |

### jobs_view (a transcript opened from either tab)

| Action | Default | |
|---|---|---|
| `close` | `esc`, `q` | Back to the list. |
| `down`, `up` | `down`, `j`, `ctrl+n` / `up`, `k`, `ctrl+p` | Scroll a line. |
| `page_down`, `page_up` | `pagedown`, `ctrl+f` / `pageup`, `ctrl+b` | |
| `half_page_down`, `half_page_up` | `ctrl+d` / `ctrl+u` | |
| `top`, `bottom` | `home`, `g` / `end`, `G` | `bottom` also follows the output. |
| `follow` | `f` | Pause or resume following. |
| `kill` | `x` | Cancel the job being viewed. |

### jobs_input (the Sessions message prompt)

Send with `submit` from `editor`.

| Action | Default | |
|---|---|---|
| `cancel` | `esc` | Drop the message. |
| `backspace` | `backspace` | |
| `clear` | `ctrl+u` | |
| `delete_word_back` | `ctrl+w` | |

### jobs_confirm (kill all, terminate)

Any other key cancels.

| Action | Default | |
|---|---|---|
| `confirm` | `y` | |

## reply

Counts (`3j`, `3[`) are typed digits, not binds.

| Action | Default | |
|---|---|---|
| `cancel` | `esc`, `ctrl+g` | Drop a pending count or selection, then close. |
| `close` | `q` | Close at once. |
| `quote` | `enter` | Quote the marks and selection (or the current unit) into the composer. |
| `mark` | `space` | Mark the current unit, or turn the selection into a mark. |
| `clear` | `c` | Clear the marks. |
| `up`, `down` | `up`, `k`, `ctrl+p` / `down`, `j`, `ctrl+n` | Previous or next unit. |
| `left`, `right` | `left`, `h`, `b`, `ctrl+b`, `alt+b` / `right`, `l`, `w`, `e`, `ctrl+f`, `alt+f` | Previous or next word. |
| `extend_up`, `extend_down` | `shift+up`, `K` / `shift+down`, `J` | Extend the selection by unit. |
| `extend_left`, `extend_right` | `shift+left`, `H`, `B` / `shift+right`, `L`, `W`, `E` | Extend the selection by word. |
| `page_up`, `page_down` | `pageup`, `alt+v` / `pagedown`, `ctrl+v` | |
| `extend_page_up`, `extend_page_down` | `shift+pageup` / `shift+pagedown` | |
| `half_up`, `half_down` | `ctrl+u` / `ctrl+d` | Half a page. |
| `top`, `bottom` | `home`, `alt+<` / `end`, `G`, `alt+>` | |
| `extend_top`, `extend_bottom` | `shift+home` / `shift+end` | |
| `goto_prefix` | `g` | Pressed twice, goes to the top. |
| `unit_start`, `unit_end` | `0`, `^`, `ctrl+a` / `$`, `ctrl+e` | First or last word of the unit. |
| `block_prev`, `block_next` | `{` / `}` | Previous or next block. |
| `prev_reply`, `next_reply` | `[`, `shift+tab`, `ctrl+alt+[` / `]`, `tab`, `ctrl+alt+]` | Older or newer reply (`ctrl+alt` is how some terminals report AltGr). |

In **Browse Transcript**, up and down move between visible rows. Left collapses a row or goes to its parent. Right expands a row or enters its first child. Shift+Up/Down extends a range. Space marks a row or the range. Copy and quote use a group's summary; `Y` copies its retained contents instead. These actions are specific to the desktop transcript:

| Action | Default | |
|---|---|---|
| `fold` | `z` | Fold or unfold the block under the cursor (not `tab`, which moves to the next reply). |
| `copy` | `y` | Copy the selection, or the block under the cursor when there is none. |
| `copy_block` | `Y` | Copy the whole block under the cursor. |
| `open_in_tile` | `o` | Open the block under the cursor in a tile of its own. |
| `quick_look` | `i` | Open the block's first image in Quick Look. |

## window (the desktop app's tabs, tiles, bars and palettes)

The terminal never reads these. Frequent actions use `cmd` or `ctrl+shift`. The rest follow the leader key `ctrl+x`, as in Emacs. On Linux, `cmd` is Super. The desktop app uses `macos:` defaults on both platforms unless you set `[gui] keyboard = "native"` on Linux to use the `linux:` defaults instead.

| Action | Default | |
|---|---|---|
| `agent_palette` | `cmd+p`, `ctrl+shift+p`, `ctrl+x b` | The palette narrowed to agents and sessions. |
| `full_palette` | `cmd+k`, `ctrl+shift+k`, `alt+x` | The palette over actions, slash commands, agents, layouts and views. |
| `next_request` | `cmd+shift+enter`, `ctrl+shift+enter`, `ctrl+x a` | Jump to the oldest request waiting on you. |
| `new_tab`, `close_tab` | `cmd+t`, `ctrl+shift+t`, `ctrl+x t 2` / `ctrl+x t 0` | |
| `next_tab`, `prev_tab` | `cmd+shift+]`, `ctrl+pagedown`, `ctrl+x t o` / `cmd+shift+[`, `ctrl+pageup`, `ctrl+x t O` | |
| `rename_tab` | `ctrl+x t r` | |
| `tab_1`, `tab_2`, `tab_3`, `tab_4`, `tab_5`, `tab_6`, `tab_7`, `tab_8`, `tab_9` | `macos:ctrl+N`, `linux:alt+N`, `ctrl+x t N` | Go to tab N (`tab_2` has no `ctrl+x t 2`: that opens a tab). Option+digit is left to typing on macOS. |
| `agent_1`, `agent_2`, `agent_3`, `agent_4`, `agent_5`, `agent_6`, `agent_7`, `agent_8`, `agent_9` | `cmd+N`, `ctrl+shift+N` | Go to the Nth agent of the agent list in the left bar: the rows it draws (folded projects and rows behind "Show more" are not counted), or only those on screen with `[gui] jump_counts = "on_screen"`. Holding the modifier shows the numbers. |
| `new_window` | `cmd+n`, `ctrl+shift+n`, `ctrl+x 5 2` | Open a window on the focused window's profile, with a new tab. |
| `new_window_profile` | none | Open a window on a profile you pick (the palette's "New Window with Profile…"). |
| `next_window` | `ctrl+x 5 o` | Bring the next window forward, wrapping. |
| `close_window` | `ctrl+x 5 0` | Close the window; its agents keep running. Closing the last window quits on Linux and not on macOS (see the desktop app's Quit). |
| `split` | `cmd+d`, `ctrl+shift+d`, `ctrl+x enter` | New Session, placed according to `[gui] open_session`. |
| `split_right`, `split_down` | `cmd+shift+\`, `ctrl+x 3` / `cmd+shift+-`, `ctrl+x 2` | |
| `close_tile` | `cmd+w`, `ctrl+shift+w`, `ctrl+x 0` | |
| `stop_agent` | `cmd+shift+w`, `ctrl+x S` | Stop the focused tile's agent (asks first; its conversation stays on disk). |
| `archive_session` | `cmd+shift+a`, `ctrl+shift+a` | Archive the focused tile's session (when it finishes, if it is working), take back a pending archive, or unarchive an archived one: the same action as `a` on its row. Stopping an agent does not archive its session. |
| `focus_next`, `focus_prev` | `ctrl+x o` / `ctrl+x O` | The next or previous tile, wrapping; never a sidebar. |
| `focus_left`, `focus_down` | `cmd+alt+left`, `ctrl+shift+h`, `ctrl+x left` / `cmd+alt+down`, `ctrl+shift+j`, `ctrl+x down` | |
| `focus_up`, `focus_right` | `cmd+alt+up`, `ctrl+shift+up`, `ctrl+x up` / `cmd+alt+right`, `ctrl+shift+l`, `ctrl+x right` | `ctrl+shift+k` is the full palette. |
| `swap_left`, `swap_down`, `swap_up`, `swap_right` | `ctrl+x shift+left`, `ctrl+x shift+down`, `ctrl+x shift+up`, `ctrl+x shift+right` | Swap the tile with its neighbour. |
| `taller`, `shorter` | `ctrl+x ^` / `ctrl+x -` | Resize the focused tile vertically. |
| `narrower`, `wider` | `ctrl+x {` / `ctrl+x }` | Resize the focused tile or sidebar horizontally. |
| `zoom` | `ctrl+x 1` | Zoom the tile, or zoom back. |
| `zoom_window` | `cmd+ctrl+m`, `ctrl+shift+m`, `ctrl+x z` | Maximize the window, or restore it. A double click on the tab bar does the same. |
| `zoom_in` | `cmd+=`, `cmd++`, `ctrl+shift+=`, `ctrl+shift++` | Make everything in the app bigger, in steps of 10% up to 300% (`[gui] zoom`). |
| `zoom_out` | `cmd+-`, `ctrl+shift+-`, `ctrl+shift+_` | Make everything in the app smaller, down to 50%. |
| `zoom_reset` | `ctrl+x =` | Back to the app's actual size, 100%. |
| `toggle_left_bar` | `cmd+b`, `ctrl+shift+b`, `ctrl+x [` | |
| `toggle_right_bar` | `cmd+alt+b`, `ctrl+shift+alt+b`, `ctrl+x ]` | |
| `focus_left_bar` | `cmd+0`, `ctrl+shift+0`, `ctrl+x s` | Open (if hidden) and focus the left sidebar directly. |
| `focus_right_bar` | `cmd+alt+0`, `ctrl+shift+alt+0`, `ctrl+x ctrl+s` | Open (if hidden) and focus the right sidebar directly. |
| `cycle_agent_scope`, `cycle_agent_group` | `ctrl+x f` / `ctrl+x g` | Cycle the sidebar filter or grouping from anywhere in the window. |
| `open_view` | `ctrl+x v` | Open the view picker, which includes Pull request (right sidebar) and Pull requests (dedicated tab). |
| `show_pr` | `ctrl+x ctrl+p` | Show the focused session's pull request panel. |
| `show_pull_requests` | `ctrl+x ctrl+r` | Open or focus the Pull Requests tab. |
| `pin_view` | `ctrl+x p` | Pin the view to its session, or unpin it. |
| `save_layout`, `switch_layout` | `ctrl+x r w` / `ctrl+x r j` | |
| `switch_profile` | `ctrl+x P` | Switch to another profile (or create one). |
| `settings` | `cmd+,`, `ctrl+shift+,` | Open the Settings window (or bring it to the front). |
| `quit` | `cmd+q`, `ctrl+x ctrl+c` | End the app, after the alert when agents are busy. |

For a sidebar with more than one view, focus the sidebar, then use `focus_up` and `focus_down` to move between its views.

## Usage (focused desktop tile)

| Keys | |
|---|---|
| `l`, `c`, `t` | Select Limits, Cost, or Tokens. |
| `tab`, `shift+tab` | Cycle the Usage tabs forward or backward. |
| `1`, `2`, `3`, `4` | Set the history range to 24 hours, 7 days, 30 days, or 90 days. |
| Up / Down, `k` / `j` | Scroll the selected view. Page Up / Page Down scroll farther; Home / End jump to the beginning or end. |
| `r` | Refresh Usage without changing tabs or ranges. |
| Escape | Close the focused Usage tile. The usual window shortcuts still work. |

## palette (the desktop app's palette, once open)

Choosing a row goes through `select`; these are the palette's own.

| Action | Default | |
|---|---|---|
| `cancel` | `esc`, `ctrl+g` | Close the palette. |
| `run` | `enter` | Run the highlighted row. |
| `next`, `prev` | `down`, `ctrl+n` / `up`, `ctrl+p` | |

## select (pickers, the ask dialog, overlays)

Text typed into a picker's filter, the free-text row or a note goes through the `editor` context, and Enter in those uses `submit` and `newline` from it.

| Action | Default | |
|---|---|---|
| `cancel` | `esc` | Close the picker; in the free-text row or a note, go back to the list. |
| `back` | `shift+tab` | Previous step of a multi-step dialog (the ask dialog's review, the permission prompt). |
| `back_empty` | `left` | The same, only while the filter is empty. |
| `move_up` | `up`, `ctrl+p` | Highlight the previous row. |
| `move_down` | `down`, `ctrl+n` | Highlight the next row. |
| `choose` | `enter` | Choose the highlighted row. |
| `note` | `tab` | Type a note on the highlighted row, where notes are offered. |
| `note_empty` | `right` | The same, only while the filter is empty. |
| `toggle` | `space` | Mark or unmark the row in a multi-select, while the filter is empty. |
| `context_up` | `pageup` | Scroll the context text above the rows up. |
| `context_down` | `pagedown` | Scroll it down. |

Shortcuts on a dialog's rows (`y`, `n`, digits and the letters some pickers give their rows) are not bindable.

In the desktop app, `move_up` and `move_down` also switch the artifact preview by highlighting another option in the question.

### overlay

| Action | Default | |
|---|---|---|
| `approval_pattern` | `e` | In a permission prompt, type a pattern instead of picking a width. |
| `memory_revert` | `r` | In the memory history, revert to the highlighted version (while the filter is empty). |
| `model_hide` | `ctrl+x` | In the terminal’s `/model` picker, hide or restore the highlighted model. Assigned roles stay listed. |
| `model_show_hidden` | `tab` | In the terminal’s `/model` picker, include hidden models or return to visible models only. |
| `open_artifact` | `o` | In an ask whose option has an artifact, open the highlighted option's artifact in the system's app (`open` on macOS, `xdg-open` on Linux): a web page, or a file on the machine mu runs on (the desktop app also opens a copy of a remote agent's file; the terminal only shows its path). Files with the extensions listed in [the desktop app's questions section](desktop-app.md#questions-with-a-picture-a-document-or-a-page) (scripts, programs, installers) are refused. |

## review (the document review, the model roles editor, the Sessions tab, the embedded terminal)

The model roles editor reads its keys through the `select` context, and the Sessions tab through `jobs`.

The document review (context `review`). Typing feedback uses the `editor` keys (`submit`, `backspace`, `kill_bol`).

| Action | Default | |
|---|---|---|
| `cancel` | `esc`, `ctrl+c` | Leave the review without deciding. |
| `feedback_back` | `esc` | While typing feedback: back to the action list. |
| `copy` | `c` | Copy the document. |
| `edit` | `ctrl+g` | Open the document in the editor (when it is a file). |
| `note` | `n` | On an action that takes an optional note: type it. |
| `toggle_focus` | `tab`, `shift+tab` | Move between the document and the actions. |
| `page_up`, `page_down` | `pageup` / `pagedown`, `space` | |
| `top`, `bottom` | `home` / `end` | |
| `scroll_up`, `scroll_down` | `up`, `k` / `down`, `j` | Document focused; scrolling down past the end moves to the actions. |
| `doc_top`, `doc_bottom` | `g` / `G` | Document focused. |
| `to_actions` | `enter`, `right`, `l` | Document focused: move to the actions. |
| `select_prev`, `select_next` | `up`, `k` / `down`, `j` | Actions focused; up from the first moves to the document. |
| `tier_prev`, `tier_next` | `left` / `right` | Actions focused: the model slider. |
| `slider_prev`, `slider_next` | `h` / `l` | The same, only while the slider shows. |
| `confirm` | `enter` | Take the selected action. |
| `open_in_tile` | `o` | The desktop app: show the document in a tile of its own. |

### terminal (the embedded terminal)

Every other key goes to the command.

| Action | Default | |
|---|---|---|
| `kill` | `esc` | Kill the command and close the view. |

## The desktop app's panels and views

Contexts the terminal never reads.

| Context | Action | Default | |
|---|---|---|---|
| `float` | `close` | `esc` | Close the floating panel. |
| `float` | `open_in_tile` | `o` | Promote the floating panel into a tile. |
| `view` | `close` | `q` | Close a review, plan, files or output tile. |
| `memory` | `save` | `macos:cmd+s`, `ctrl+s` | Save the memory file. |
| `rename` | `keep` | `enter` | Keep the tab name being typed. |
| `rename` | `cancel` | `esc` | Revert the tab name. |

## pr (the desktop app's pull request panel)

| Action | Default | |
|---|---|---|
| `merge` | `m` | Confirm a merge, or add the pull request to a required queue. |
| `merge_options` | `.` | Open or close the merge options. |
| `method_squash` | `1` | Select squash and merge. |
| `method_merge` | `2` | Select a merge commit. |
| `method_rebase` | `3` | Select rebase and merge. |
| `commit_title` | `t` | Focus the merge commit title. |
| `commit_message` | `T` | Focus the merge commit message. |
| `auto_merge` | `A` | Enable or disable auto-merge. |
| `delete_after` | `D` | Toggle branch deletion after merge. |
| `delete_branch` | `d` | Confirm deletion of a closed or merged PR's branch. |
| `update_branch` | `u` | Update a branch that is behind its base. |
| `reopen` | `O` | Reopen a closed, unmerged pull request. |
| `draft` | `v` | Convert the pull request to a draft. |
| `edit` | `e` | Edit the pull request. |
| `merge_stack` | `M` | Merge the stack. |
| `close` | `x` | Close the pull request. |
| `ready` | `alt+r` | Mark the draft as ready for review. |
| `rerun` | `alt+shift+r` | Re-run failed checks. |
| `send` | `a` | Send the selected failing check, comment or thread to the session's agent. |
| `open` | `o` | Open the pull request, or the selected check log, linked issue or more-on-GitHub row. |
| `refresh` | `g` | Refresh the pull request details. |
| `copy_url` | `y` | Copy the pull request URL. |
| `rebase_stack` | `B` | Ask the agent to rebase the stack. |
| `activate` | `enter` | Activate the highlighted control or pin the selected stack PR. |
| `back` | `backspace` | Return from a pinned PR to the session's default PR. |
| `toggle_passing` | `space` | Toggle the selected description, passing-checks or review thread fold. |
| `files` | `f` | Open the pull request's Files Changed tile. |
| `check_log` | `l` | Toggle the inline job log on the selected failing GitHub Actions check. |
| `conversation` | `C` | Write a conversation comment. |
| `edit_comment` | `E` | Edit the selected conversation comment when GitHub allows it. |
| `delete_comment` | `alt+d` | Confirm deleting the selected conversation comment when GitHub allows it. |
| `reply` | `r` | Reply to the selected review thread. |
| `resolve` | `R` | Resolve or reopen the selected review thread. |
| `send_review` | `F` | Send unresolved review threads together to the agent. |
| `dismiss_review` | `X` | Enter a reason to dismiss the selected review. |

## pr_write (the PR panel's review editor)

| Action | Default | |
|---|---|---|
| `post` | `macos:super+enter`, `ctrl+enter` | Post the comment or confirm review dismissal. |
| `cancel` | `esc` | Cancel editing. |

## pull_requests (the desktop app's Pull Requests list)

| Action | Default | |
|---|---|---|
| `up` | `up`, `k` | Move up in the results. |
| `down` | `down`, `j` | Move down in the results. |
| `next` | `tab`, `shift+tab` | Switch between the two searches. |
| `review_requested` | `1` | Show PRs requesting your review. |
| `my_prs` | `2` | Show your open PRs. |
| `search` | `3` | Search pull requests on GitHub. |
| `filter` | `/` | Focus the pull request filter or search input. |
| `files` | `f` | Open Files Changed directly for the selected PR. |
| `open` | `enter` | Open the owning session, or pin the selected PR if it has no owner. |
| `browser` | `o` | Open the selected PR on GitHub. |
| `refresh` | `g` | Refresh both searches. |

## pr_diff (the desktop app's focused PR diff tile)

| Action | Default | |
|---|---|---|
| `up` | `up`, `k` | Move up in the file list or diff. |
| `down` | `down`, `j` | Move down in the file list or diff. |
| `focus` | `tab`, `shift+tab` | Switch focus between the file list and the diff. |
| `select` | `enter` | Load the selected file's diff. |
| `viewed` | `v` | Mark the selected file viewed or unviewed. |
| `scope` | `s` | Cycle the diff scope. |
| `prev_commit` | `[` | Show the previous commit in the one-commit scope. |
| `next_commit` | `]` | Show the next commit in the one-commit scope. |
| `next_thread` | `n` | Go to the next review thread. |
| `prev_thread` | `p` | Go to the previous review thread. |
| `fold` | `space` | Fold or unfold the selected section of the diff. |
| `open` | `o` | Open the selected file on GitHub. |
| `close` | `q`, `esc` | Close the PR diff tile. |
| `comment` | `c` | Write a comment on the selected line or range. |
| `range` | `V` | Toggle range selection; use the usual up/down keys to extend it. |
| `range_up` | `shift+up` | Extend the selected range up. |
| `range_down` | `shift+down` | Extend the selected range down. |
| `reply` | `r` | Reply to the selected thread. |
| `resolve` | `R` | Resolve or reopen the selected thread. |
| `review` | `S` | Open the submit-review form. |
| `discard` | `D` | Confirm discarding the pending review. |
| `delete_comment` | `d` | Confirm deleting the selected pending comment. |
| `edit_comment` | `e` | Edit the selected pending comment. |
| `file_comment` | `F` | Write a file-level comment on the selected file. |
| `filter` | `/` | Filter the file list by path. |
| `find` | `macos:super+f`, `ctrl+f` | Find text in the current file's diff. |
| `split` | `x` | Toggle between unified and side-by-side split diff views. |
| `whitespace` | `W` | Toggle ignoring whitespace-only changes. |
| `copy` | `y` | Copy the selected diff line or range to the clipboard. |
| `prev_file` | `{` | Jump to the previous changed file. |
| `next_file` | `}` | Jump to the next changed file. |

## pr_diff_write (the diff's review editor)

| Action | Default | |
|---|---|---|
| `approve` | `ctrl+1` | Select Approve. |
| `request_changes` | `ctrl+2` | Select Request changes. |
| `review_comment` | `ctrl+3` | Select Comment. |
| `post` | `macos:super+enter`, `ctrl+enter` | Add the pending comment, post the reply, or submit the review. |
| `cancel` | `esc` | Cancel editing. |

In the diff review form, `Tab`/`Shift+Tab` move between the text and buttons. On a button, `←`/`→` move between controls and `Enter`/`Space` activate it.

In the PR edit form, `Tab`/`Shift+Tab` move between fields, `↑`/`↓` and `Enter` choose from a picker, `Esc` closes the picker or cancels editing, and `Cmd+Enter`/`Ctrl+Enter` saves. On the form buttons, `←`/`→` move between buttons and `Enter`/`Space` activate the selected button. In a merge commit field, `Esc` returns focus to the panel without discarding the text.

## wizard (login, custom providers, MCP)

| Action | Default | |
|---|---|---|
| `cancel` | `esc` | Give up on a sign-in, the API-key or command entry, or the MCP wizard; in the custom-provider panel, go back. |

Accepting a typed value uses the `editor` context's `submit`.
