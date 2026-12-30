//! The rules: one `#[test]` each. See `mod.rs` for how a violation is silenced.

use super::{Hit, Rule, Source, check, check_in, copy_sources, sources};
use crate::ux::copy::LOWERCASE_OK;

/// The words a user-facing string must not contain: internal terms, ids and the names of unfinished work. One list.
const BANNED_COPY: &[&str] =
    &["local://", "mcp:", "@default", "host process", "bridge", "spiral", "not in the app yet", "not yet"];
/// Banned as written, case and all: `Phase ` and the shared crates' notices (`connection lost;`, `retrying in `),
/// which only their functions build.
const BANNED_COPY_EXACT: &[&str] = &["Phase ", "connection lost;", "retrying in "];
/// A raw id interpolated into text a user reads.
const RAW_IDS: &[&str] = &["{id}", "{id:", "{uuid}", "{agent_id}", "{session_id}"];

/// Calls whose first string argument is shown to the user as a note or a status line.
const NOTE_CALLERS: &[&str] = &[
    ".say(",
    ".error(",
    ".notice(",
    "Note::info(",
    "Note::error(",
    "Refusal::new(",
    "Refusal::failed(",
    "Alert::new(",
    "note(t, ",
    "status(t, ",
    ".fail(",
    "line: ",
];

/// Words an allow on a truncated text names its full-text route with.
const FULL_TEXT_ROUTES: &[&str] = &["tooltip", "wrap", "detail", "copy", "full text", "expands", "scroll"];

fn hits_of(src: &Source, pats: &[(&str, bool)]) -> Vec<Hit> {
    pats.iter().flat_map(|(p, word)| src.find_all(p, *word)).map(|off| Hit { line: src.line_of(off) }).collect()
}

fn is_file(src: &Source, names: &[&str]) -> bool {
    names.iter().any(|n| src.path == format!("src/{n}"))
}

fn is_use_line(src: &Source, line: usize) -> bool {
    let t = src.raw[line - 1].trim_start();
    t.starts_with("use ") || t.starts_with("pub use ") || t.starts_with("pub(crate) use ")
}

// ------------------------------------------------------------------------------------------------ rules

const DEAD_CODE: Rule = Rule {
    name: "dead-code",
    intent: "no `allow(dead_code)`: unused code is deleted, wired, or put behind `cfg(feature = \"shots\")`",
    reason_names: &[],
    scan: |src| hits_of(src, &[("allow(dead_code)", false), ("expect(dead_code)", false)]),
};

const SWALLOWED_ERROR: Rule = Rule {
    name: "swallowed-error",
    intent: "an error is shown or returned, never dropped (`let _ =`, `.ok()`, `Err(_) =>`, `unwrap_or_default()`, \
             `if let Ok` without else) and nothing prints to a console",
    reason_names: &[],
    scan: |src| {
        let mut hits =
            hits_of(src, &[("let _ =", true), (".ok()", false), ("Err(_) =>", true), ("unwrap_or_default()", false)]);
        if !is_file(src, &["main.rs"]) {
            hits.extend(hits_of(
                src,
                &[
                    ("eprintln!", true),
                    ("eprint!", true),
                    ("println!", true),
                    ("print!(", true),
                    ("dbg!", true),
                    ("log::", true),
                    ("tracing::", true),
                    ("warn!(", true),
                    ("error!(", true),
                    ("info!(", true),
                    ("debug!(", true),
                    ("trace!(", true),
                ],
            ));
        }
        for off in src.find_all("if let Ok(", true) {
            let mut depth = 0usize;
            let mut open = None;
            for (k, b) in src.code.bytes().enumerate().skip(off) {
                match b {
                    b'(' | b'[' => depth += 1,
                    b')' | b']' => depth = depth.saturating_sub(1),
                    b'{' if depth == 0 => {
                        open = Some(k);
                        break;
                    }
                    _ => {}
                }
            }
            let Some(end) = open.and_then(|o| src.balanced(o)) else { continue };
            if !src.code[end + 1..].trim_start().starts_with("else") {
                hits.push(Hit { line: src.line_of(off) });
            }
        }
        hits
    },
};

const RAW_POINTER_HANDLER: Rule = Rule {
    name: "raw-pointer-handler",
    intent: "a click is wired with `ux::press`, which sets the cursor and hover; drags and selection allow \
             the line with a reason",
    reason_names: &[],
    scan: |src| {
        if is_file(src, &["ux/press.rs"]) {
            return Vec::new();
        }
        hits_of(src, &[(".on_click(", false), (".on_mouse_down(", false), (".on_mouse_up(", false)])
    },
};

const FOCUS_BINDING_AS_CONTROL_ROUTE: Rule = Rule {
    name: "focus-binding-as-control-route",
    intent: "a control's KeyRoute must perform the same action as the pointer handler; moving tile focus is not activation",
    reason_names: &[],
    scan: |src| {
        src.find_all("KeyRoute::Bind", true)
            .into_iter()
            .filter_map(|at| {
                let rest = &src.code[at + "KeyRoute::Bind".len()..];
                let args = rest.trim_start();
                args.starts_with('(').then_some((at, src.code.len() - args.len()))
            })
            .filter_map(|(at, open)| {
                let end = src.balanced(open)?;
                src.code[open..end]
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .any(|name| {
                        matches!(
                            name,
                            "WINDOW_FOCUS_UP" | "WINDOW_FOCUS_DOWN" | "WINDOW_FOCUS_LEFT" | "WINDOW_FOCUS_RIGHT"
                        )
                    })
                    .then(|| Hit { line: src.line_of(at) })
            })
            .collect()
    },
};

const CURSOR_WITHOUT_HANDLER: Rule = Rule {
    name: "cursor-without-handler",
    intent: "the pointer cursor comes from `ux::press`, which also takes the handler",
    reason_names: &[],
    scan: |src| {
        if is_file(src, &["ux/press.rs"]) {
            return Vec::new();
        }
        hits_of(src, &[("cursor_pointer()", false)])
    },
};

const HOVER_WITHOUT_HANDLER: Rule = Rule {
    name: "hover-without-handler",
    intent: "the hover fill comes from `ux::press`, which also takes the handler",
    reason_names: &[],
    scan: |src| {
        if is_file(src, &["ux/press.rs"]) {
            return Vec::new();
        }
        hits_of(src, &[(".hover(", false)])
    },
};

const LITERAL_COLOUR: Rule = Rule {
    name: "literal-colour",
    intent: "colours are `theme.rs` roles, never literals",
    reason_names: &[],
    scan: |src| {
        if is_file(src, &["theme.rs"]) {
            return Vec::new();
        }
        hits_of(
            src,
            &[
                ("rgb(", true),
                ("rgba(", true),
                ("hsla(", true),
                ("hsl(", true),
                ("gpui::white", false),
                ("gpui::black", false),
                ("gpui::red(", false),
                ("gpui::green(", false),
                ("gpui::blue(", false),
                ("gpui::yellow(", false),
                ("opaque_grey(", true),
                ("white()", true),
                ("black()", true),
            ],
        )
    },
};

const KEY_LITERAL: Rule = Rule {
    name: "key-literal",
    intent: "keys are matched through the keymap (`keys.rs`), never by a literal key name or `KeyCode`",
    reason_names: &[],
    scan: |src| {
        if is_file(src, &["keys.rs", "settings/keys.rs"]) {
            return Vec::new();
        }
        let mut hits =
            hits_of(src, &[(".key.as_str()", false), ("KeyCode::", true), ("Key::plain(", true), ("Key::ctrl(", true)]);
        for op in ["==", "!="] {
            for off in src.find_all(&format!(".key {op} \""), false) {
                hits.push(Hit { line: src.line_of(off) });
            }
            for off in src.find_all(&format!("\" {op} "), false) {
                let rest = &src.code[off + 5..];
                if rest.starts_with(|c: char| c.is_alphabetic())
                    && rest
                        .split(|c: char| !(c.is_alphanumeric() || c == '.' || c == '_'))
                        .next()
                        .is_some_and(|w| w.ends_with(".key"))
                {
                    hits.push(Hit { line: src.line_of(off) });
                }
            }
        }
        hits
    },
};

/// Byte ranges of the code that runs off the UI thread: a `guard::spawn`/`guard::background` call, or a function that
/// asserts `guard::blocking`.
fn off_thread(src: &Source) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    for pat in ["guard::spawn(", "guard::background(", "background_executor().spawn(", "background_spawn("] {
        for off in src.find_all(pat, false) {
            let open = off + pat.len() - 1;
            if let Some(end) = src.balanced(open) {
                ranges.push((off, end));
            }
        }
    }
    for (_, open, end) in src.fns() {
        if src.code[open..end].contains("guard::blocking(") {
            ranges.push((open, end));
        }
    }
    ranges
}

const UI_THREAD_IO: Rule = Rule {
    name: "ui-thread-io",
    intent: "no file access or program start outside `guard::spawn`/`guard::background` or a function that calls \
             `guard::blocking`: the UI thread never waits on the disk",
    reason_names: &[],
    scan: |src| {
        if is_file(src, &["guard.rs"]) {
            return Vec::new();
        }
        let ranges = off_thread(src);
        let pats: &[(&str, bool)] = &[
            ("std::fs::", true),
            ("fs::", true),
            ("tokio::fs", true),
            ("Command::new", true),
            (".exists()", false),
            (".is_file()", false),
            (".is_dir()", false),
            ("metadata(", true),
            ("read_dir(", true),
            ("canonicalize(", true),
            ("File::open", true),
            ("File::create", true),
            ("OpenOptions::new", true),
            ("read_to_string(", true),
            ("create_dir_all(", true),
        ];
        pats.iter()
            .flat_map(|(p, word)| src.find_all(p, *word))
            .filter(|off| !ranges.iter().any(|(a, b)| (*a..=*b).contains(off)))
            .map(|off| src.line_of(off))
            .filter(|&line| !is_use_line(src, line))
            .map(|line| Hit { line })
            .collect()
    },
};

/// Whether `off` (inside the body that starts at `body`) is in a closure: a handler or a task, which runs later.
fn in_closure(src: &Source, body: usize, off: usize) -> bool {
    let mut stack: Vec<bool> = Vec::new();
    let bytes = src.code.as_bytes();
    for k in body..off {
        match bytes[k] {
            b'{' => {
                let before = src.code[..k].trim_end();
                stack.push(before.ends_with('|'));
            }
            b'}' => {
                stack.pop();
            }
            _ => {}
        }
    }
    if stack.iter().any(|&c| c) {
        return true;
    }
    let line = &src.code[src.line_start(off)..off];
    line.contains("move |") || line.contains("(|") || line.contains(", |")
}

const RENDER_PURITY: Rule = Rule {
    name: "render-purity",
    intent: "a render draws and nothing else: no focus, window title, task, global, send or file access in `render` \
             or `render_*` outside a handler closure",
    reason_names: &[],
    scan: |src| {
        let pats = [
            ".focus(",
            "set_window_title",
            ".spawn(",
            "spawn_in(",
            "set_global(",
            ".update_global(",
            ".send(",
            ".call(",
            "fs::",
            "File::",
            "Command::new",
            "read_to_string(",
        ];
        let mut hits = Vec::new();
        for (name, open, end) in src.fns() {
            if name != "render" && !name.starts_with("render_") {
                continue;
            }
            for p in pats {
                for (rel, _) in src.code[open..end].match_indices(p) {
                    let off = open + rel;
                    if !in_closure(src, open, off) {
                        hits.push(Hit { line: src.line_of(off) });
                    }
                }
            }
        }
        hits
    },
};

/// String literals that are not user copy: assertion and panic messages.
fn is_message_context(src: &Source, off: usize) -> bool {
    let before = &src.code[src.line_start(off)..off];
    ["panic!(", "expect(", "assert", "unreachable!(", "todo!(", "#[", "include_str!("]
        .iter()
        .any(|m| before.contains(m))
}

const INLINE_CONFIRM: Rule = Rule {
    name: "inline-confirm",
    intent: "a destructive step asks with a native alert (`ux::confirm`), never with a typed `y`",
    reason_names: &[],
    scan: |src| {
        src.strings
            .iter()
            .filter(|s| {
                let t = s.text.to_lowercase();
                ["y confirms", "press y", "(y/n)", "[y/n]", "y/n", "y to confirm"].iter().any(|p| t.contains(p))
            })
            .map(|s| Hit { line: s.line + 1 })
            .collect()
    },
};

const BANNED_COPY_RULE: Rule = Rule {
    name: "banned-copy",
    intent: "user-facing text carries no internal term, id or unfinished-work wording (see `BANNED_COPY`)",
    reason_names: &[],
    scan: |src| {
        src.strings
            .iter()
            .filter(|s| s.text.contains(char::is_whitespace) && !is_message_context(src, s.offset))
            .filter(|s| {
                let lower = s.text.to_lowercase();
                BANNED_COPY.iter().any(|w| lower.contains(w))
                    || BANNED_COPY_EXACT.iter().any(|w| s.text.contains(w))
                    || RAW_IDS.iter().any(|w| s.text.contains(w))
            })
            .map(|s| Hit { line: s.line + 1 })
            .collect()
    },
};

const COPY_CASE: Rule = Rule {
    name: "copy-case",
    intent: "a note or a status line starts with a capital letter (deliberate lowercase is in `LOWERCASE_OK`)",
    reason_names: &[],
    scan: |src| {
        let mut hits = Vec::new();
        for s in &src.strings {
            let Some(first) = s.text.chars().next() else { continue };
            if !first.is_lowercase()
                || LOWERCASE_OK.iter().any(|p| s.text.starts_with(p))
                || is_message_context(src, s.offset)
            {
                continue;
            }
            let from = s.offset.saturating_sub(80).max(src.line_start(s.offset).saturating_sub(200));
            let before = &src.code[from..s.offset];
            let Some((at, caller)) =
                NOTE_CALLERS.iter().filter_map(|c| before.rfind(c).map(|i| (i, *c))).max_by_key(|(i, _)| *i)
            else {
                continue;
            };
            let between = before[at + caller.len()..]
                .replace("format!(", "")
                .replace("String::from(", "")
                .replace(['&', ' ', '\n'], "");
            if between.is_empty() {
                hits.push(Hit { line: s.line + 1 });
            }
        }
        hits
    },
};

/// Plural-looking words after an interpolation that are not a counted noun: verbs and adverbs.
const NOT_NOUNS: &[&str] = &[
    "this", "does", "plus", "less", "always", "unless", "across", "alias", "status", "yes", "blocks", "applies",
    "takes", "controls", "exits", "keeps", "offers", "listens", "shows",
];

/// Whether `text` has `{…}` followed by a space and a plural noun: a count must agree with its noun (`ux::copy::count`).
fn has_plural_count(text: &str) -> bool {
    text.match_indices('}').any(|(i, _)| {
        let Some(rest) = text[i + 1..].strip_prefix(' ') else { return false };
        let word: String = rest.chars().take_while(char::is_ascii_lowercase).collect();
        text[..i].rfind('{').is_some_and(|o| !text[o + 1..i].contains(' ') && !text[..o].ends_with('$'))
            && word.len() >= 4
            && word.ends_with('s')
            && !word.ends_with("ss")
            && !NOT_NOUNS.contains(&word.as_str())
    })
}

const PLURAL_COUNT: Rule = Rule {
    name: "plural-count",
    intent: "a count agrees with its noun: `ux::copy::count(n, \"line\", \"lines\")`, never `{n} lines`",
    reason_names: &[],
    scan: |src| {
        src.strings
            .iter()
            .filter(|s| !is_message_context(src, s.offset) && has_plural_count(&s.text))
            .map(|s| Hit { line: s.line + 1 })
            .collect()
    },
};

/// Where text from a shared crate is read, as the draw code names it: a notice or error block's text, a retry or
/// reconnect notice.
const SHARED_TEXT: &[&str] = &[
    "Block::Notice { text",
    "Block::Error { text",
    "AgentEvent::Notice(",
    "retry_notice(",
    "reconnect_notice(",
    "RECONNECT_NOTICE",
];
/// What makes shared text a sentence: `ux::copy::sentence`, or a `Sentence`, which only it makes.
const SENTENCE_SINKS: &[&str] = &["Sentence", "sentence("];

/// Whether `path` draws: the views, the shell and the tile, the notifications.
fn draws(path: &str) -> bool {
    path.starts_with("src/views/")
        || path.starts_with("src/shell/")
        || ["src/shell.rs", "src/tile_views.rs", "src/notify.rs"].contains(&path)
}

const SHARED_TEXT_RULE: Rule = Rule {
    name: "shared-text",
    intent: "text from a shared crate (a notice or error block, a retry or reconnect notice) arrives in lowercase: a \
             function of the draw code that reads it goes through `ux::copy::sentence` or a `Sentence`",
    reason_names: &[],
    scan: |src| {
        if !draws(&src.path) {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for (_, open, end) in src.fns() {
            let body = &src.code[open..end];
            if SENTENCE_SINKS.iter().any(|s| body.contains(s)) {
                continue;
            }
            for p in SHARED_TEXT {
                hits.extend(
                    body.match_indices(p)
                        .filter(|(rel, _)| !body[..*rel].ends_with(|c: char| c.is_alphanumeric() || c == '_'))
                        .map(|(rel, _)| Hit { line: src.line_of(open + rel) }),
                );
            }
        }
        hits
    },
};

const TRUNCATE_NEEDS_FULL_TEXT: Rule = Rule {
    name: "truncate-needs-full-text",
    intent: "text that is cut short can be read in full another way: the allow names it (tooltip, wrap, detail, copy)",
    reason_names: FULL_TEXT_ROUTES,
    scan: |src| hits_of(src, &[(".truncate()", false), ("text_ellipsis", true), (".text_ellipsis(", false)]),
};

const WINDOW_MIN_SIZE: Rule = Rule {
    name: "window-min-size",
    intent: "every window sets `window_min_size`, so no layout is squeezed below what it can draw",
    reason_names: &[],
    scan: |src| {
        src.find_all("WindowOptions {", true)
            .into_iter()
            .filter(|&off| {
                let open = off + "WindowOptions ".len();
                src.balanced(open).is_none_or(|end| !src.code[open..end].contains("window_min_size"))
            })
            .map(|off| Hit { line: src.line_of(off) })
            .collect()
    },
};

const WHOLE_WINDOW_REDRAW: Rule = Rule {
    name: "whole-window-redraw",
    intent: "nothing draws the whole window again at a frame rate: `with_animation` re-renders its view on every \
             display frame and `window.refresh()` ignores every cached region (`pane.rs`); a spinner turns on the \
             compositor (`Glyph`), and a region that changes is notified, not refreshed",
    reason_names: &[],
    scan: |src| {
        hits_of(
            src,
            &[
                ("with_animation(", false),
                ("with_animation_id(", false),
                ("window.refresh()", false),
                ("refresh_windows()", false),
            ],
        )
    },
};

const SECRET_BULLETS: Rule = Rule {
    name: "secret-bullets",
    intent: "a secret is drawn through `ux::secret` (bullets only): no `•` literal and no `masked: bool` parameter \
             elsewhere, since a flag lets a secret be drawn as typed",
    reason_names: &[],
    scan: |src| {
        if src.path == "src/ux/secret.rs" {
            return Vec::new();
        }
        let mut hits = hits_of(src, &[("masked: bool", false)]);
        hits.extend(src.strings.iter().filter(|s| s.text.contains('•')).map(|s| Hit { line: s.line + 1 }));
        hits
    },
};

const FIXED_SIZE: Rule = Rule {
    name: "fixed-size",
    intent: "a view's sizes are `zoom::pt`, which follows `[gui] zoom`: a style method given `px(…)` keeps its size \
             when the app zooms",
    reason_names: &[],
    scan: |src| {
        ["(px(", "(gpui::px("]
            .iter()
            .flat_map(|p| src.find_all(p, false))
            .filter(|&i| src.code[..i].trim_end_matches(super::ident_char).ends_with('.'))
            .map(|off| Hit { line: src.line_of(off) })
            .collect()
    },
};

const RAW_BUTTON: Rule = Rule {
    name: "raw-button",
    intent: "a row of buttons is `ux::buttons::row`, which moves the active button with Tab and the arrows; a raw \
             `button(` call allows the line with the reason its keys differ (a list picker, a lone button)",
    reason_names: &[],
    scan: |src| {
        if is_file(src, &["ux/buttons.rs", "views/mod.rs"]) {
            return Vec::new();
        }
        hits_of(src, &[("button(", true)])
    },
};

/// Every rule an allow may name.
const RULE_NAMES: &[&str] = &[
    "dead-code",
    "swallowed-error",
    "raw-pointer-handler",
    "focus-binding-as-control-route",
    "cursor-without-handler",
    "hover-without-handler",
    "literal-colour",
    "key-literal",
    "ui-thread-io",
    "render-purity",
    "inline-confirm",
    "banned-copy",
    "copy-case",
    "plural-count",
    "shared-text",
    "truncate-needs-full-text",
    "window-min-size",
    "whole-window-redraw",
    "fixed-size",
    "destructive-without-confirmed",
    "secret-bullets",
    "raw-button",
];

const ALLOW_SYNTAX: Rule = Rule {
    name: "allow-syntax",
    intent: "an allow reads `// gate: allow(<rule>) <reason>` with a known rule and a reason",
    reason_names: &[],
    scan: |src| {
        src.allows()
            .into_iter()
            .filter(|a| {
                !a.well_formed
                    || a.rules.is_empty()
                    || a.rules.iter().any(|r| !RULE_NAMES.contains(&r.as_str()))
                    || a.reason.split_whitespace().count() < 2
            })
            .map(|a| Hit { line: a.line + 1 })
            .collect()
    },
};

macro_rules! gate {
    ($($test:ident => $rule:ident),* $(,)?) => {
        $(
            #[test]
            fn $test() {
                check(&$rule);
            }
        )*
    };
}

gate! {
    dead_code => DEAD_CODE,
    swallowed_error => SWALLOWED_ERROR,
    raw_pointer_handler => RAW_POINTER_HANDLER,
    focus_binding_as_control_route => FOCUS_BINDING_AS_CONTROL_ROUTE,
    cursor_without_handler => CURSOR_WITHOUT_HANDLER,
    hover_without_handler => HOVER_WITHOUT_HANDLER,
    literal_colour => LITERAL_COLOUR,
    key_literal => KEY_LITERAL,
    ui_thread_io => UI_THREAD_IO,
    render_purity => RENDER_PURITY,
    inline_confirm => INLINE_CONFIRM,
    shared_text => SHARED_TEXT_RULE,
    truncate_needs_full_text => TRUNCATE_NEEDS_FULL_TEXT,
    window_min_size => WINDOW_MIN_SIZE,
    whole_window_redraw => WHOLE_WINDOW_REDRAW,
    fixed_size => FIXED_SIZE,
    secret_bullets => SECRET_BULLETS,
    raw_button => RAW_BUTTON,
    allow_syntax => ALLOW_SYNTAX,
}

/// The copy rules also read the scenes and the shots samples.
macro_rules! copy_gate {
    ($($test:ident => $rule:ident),* $(,)?) => {
        $(
            #[test]
            fn $test() {
                check_in(&$rule, copy_sources());
            }
        )*
    };
}

copy_gate! {
    banned_copy => BANNED_COPY_RULE,
    copy_case => COPY_CASE,
    plural_count => PLURAL_COUNT,
}

/// The calls and names a destructive step bottoms out in: stopping or killing an agent, a turn, a job or a process,
/// deleting or moving files, removing a key, a sign-in, a server or a role, reverting memory,
/// clearing a key binding. Matched in code, as whole words.
const DESTRUCTIVE_PRIMITIVES: &[&str] = &[
    "Command::Cancel",
    "Command::Withdraw",
    "Command::Stop",
    "Command::Interrupt",
    "Command::KillJobs",
    "Command::Exit",
    "begin_move(",
    "migration::relocate(",
    "Command::Rewind",
    "stop_agent(",
    "stop_agent_spawned(",
    "cancel_agent(",
    "run_blocking(",
    "install_software(",
    "terminate_group(",
    "start_kill(",
    "remove_file(",
    "remove_dir(",
    "remove_dir_all(",
    "fs::rename(",
    "Started::remove(",
    "chatgpt::sign_out(",
    "pr_act::merge(",
    "pr_act::merge_stack(",
    "pr_act::discard_review(",
    "pr_act::delete_review_comment(",
    "pr_act::delete_conversation_comment(",
    "pr_act::dismiss_review(",
    "pr_act::close(",
    "pr_act::delete_branch(",
    "actions::merge(",
    "actions::merge_stack(",
    "actions::discard_review(",
    "actions::delete_review_comment(",
    "actions::delete_conversation_comment(",
    "actions::dismiss_review(",
    "actions::close(",
    "actions::delete_branch(",
    "c.discard_review(",
    "c.delete_pending_comment(",
    "c.delete_conversation_comment(",
    "c.dismiss_review(",
    "REMOVE_KEY",
    "MCP_REMOVE",
    "MCP_UNTRUST",
    "DELETE_SET",
    "CHATGPT_SIGN_OUT",
    "CHATGPT_FORGET",
    "CHATGPT_REVOKE",
    "STATE_REMOVE_RECIPIENT",
    "STOP_SESSION",
    "TERMINATE_SESSION",
    "EDIT_CUSTOM_ROLE",
    "chords: None",
];
/// Host method names that are destructive, as the string a call carries.
const DESTRUCTIVE_METHODS: &[&str] = &["memory/revert"];

fn ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Whether the function whose body opens at `open` takes a `Confirmed` parameter. `Option<Confirmed>` is the alert's
/// answer being dispatched and a `Confirmed` inside a closure bound is passed on: neither is a proof.
fn takes_confirmed(src: &Source, open: usize) -> bool {
    let head = &src.code[..open];
    let sig = &head[head.rfind("fn ").unwrap_or(0)..];
    [": Confirmed", ": ux::Confirmed", ": crate::ux::Confirmed"].iter().any(|p| sig.contains(p))
}

/// Every destructive call: its offset and the body offset of the innermost function around it (none outside one).
fn destructive_calls(src: &Source) -> Vec<(usize, Option<usize>)> {
    let fns = src.fns();
    let bytes = src.code.as_bytes();
    let mut at: Vec<usize> = Vec::new();
    for pat in DESTRUCTIVE_PRIMITIVES {
        let trailing_word = ident_byte(pat.as_bytes()[pat.len() - 1]);
        at.extend(
            src.find_all(pat, pat.as_bytes()[0].is_ascii_alphabetic())
                .into_iter()
                .filter(|&i| !trailing_word || !bytes.get(i + pat.len()).is_some_and(|&b| ident_byte(b))),
        );
    }
    at.extend(src.strings.iter().filter(|s| DESTRUCTIVE_METHODS.contains(&s.text.as_str())).map(|s| s.offset));
    at.into_iter()
        .map(|i| (i, fns.iter().filter(|(_, o, c)| *o < i && i < *c).min_by_key(|(_, o, c)| c - o).map(|f| f.1)))
        .collect()
}

const DESTRUCTIVE_WITHOUT_CONFIRMED: Rule = Rule {
    name: "destructive-without-confirmed",
    intent: "a call that stops, kills, deletes, removes or overwrites sits in a function that takes `Confirmed` (made \
             only by the native alert), or says why none is needed",
    reason_names: &[],
    scan: |src| {
        destructive_calls(src)
            .into_iter()
            .filter(|(_, open)| open.is_some_and(|o| !takes_confirmed(src, o)))
            .map(|(i, _)| Hit { line: src.line_of(i) })
            .collect()
    },
};

#[test]
fn destructive_without_confirmed() {
    check(&DESTRUCTIVE_WITHOUT_CONFIRMED);
}

/// The other way round: a function that takes `Confirmed` reaches a listed primitive, so the list cannot fall behind.
#[test]
fn every_confirmed_function_reaches_a_destructive_primitive() {
    let mut idle = Vec::new();
    for src in sources().iter().filter(|s| s.path != "src/ux/mod.rs") {
        let calls = destructive_calls(src);
        for (name, open, _) in src.fns() {
            if !src.skipped(src.line_of(open)) && takes_confirmed(src, open) && !calls.iter().any(|c| c.1 == Some(open))
            {
                idle.push(format!("{}: {name}", src.path));
            }
        }
    }
    assert!(idle.is_empty(), "takes `Confirmed` but calls no DESTRUCTIVE_PRIMITIVES entry (add it): {idle:?}");
}

/// The functions that hand a secret's text on (to the agent, the host or a flow), as `(file, function)`. The text
/// leaves `ux::secret` by `expose_for_send` only, so nothing else can put it in an element.
const SECRET_SENDERS: &[(&str, &str)] = &[("src/session/input.rs", "dock_key"), ("src/setup.rs", "submit")];

/// The shipped functions that call `expose_for_send`, as `(file, function)`.
fn exposures(src: &Source) -> Vec<(String, String)> {
    if src.path == "src/ux/secret.rs" {
        return Vec::new();
    }
    let fns = src.fns();
    let mut out = Vec::new();
    for off in src.find_all("expose_for_send(", false) {
        if src.skipped(src.line_of(off)) {
            continue;
        }
        let owner = fns.iter().filter(|(_, open, close)| *open < off && off < *close).max_by_key(|(_, open, _)| *open);
        out.push((src.path.clone(), owner.map_or_else(|| "<outside a function>".to_string(), |(n, _, _)| n.clone())));
    }
    out
}

#[test]
fn a_secret_leaves_only_by_a_listed_send_function() {
    let mut found: Vec<(String, String)> = sources().iter().flat_map(exposures).collect();
    found.sort();
    found.dedup();
    let mut listed: Vec<(String, String)> =
        SECRET_SENDERS.iter().map(|(f, n)| (f.to_string(), n.to_string())).collect();
    listed.sort();
    assert_eq!(found, listed, "`expose_for_send` is called only in the functions listed in SECRET_SENDERS");
}

#[test]
fn a_masked_composer_draws_bullets_before_it_reaches_the_engine() {
    let src = sources().iter().find(|s| s.path == "src/views/composer.rs").expect("the composer's source");
    let (_, open, close) = src.fns().into_iter().find(|(n, _, _)| n == "field").expect("the composer's `field`");
    let body = &src.code[open..close];
    let masked = body.find("composer.masked()").expect("`field` branches on the masked composer");
    let engine = body.find("input.element(").expect("`field` draws the engine");
    assert!(masked < engine, "a masked composer returns its bullets before the engine's text is drawn");
}

#[test]
fn journeys_wait_for_state_not_wall_time() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    super::walk(&root.join("src/e2e"), &mut files, false);
    assert!(!files.is_empty());
    files.push(root.join("src/app/tests.rs"));
    let mut violations = Vec::new();
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let src = Source::parse(path.strip_prefix(root).unwrap().to_str().unwrap(), &text);
        for (i, line) in src.code.lines().enumerate() {
            let code: String = line.split_whitespace().collect();
            let shell_sleep =
                src.raw[i].split_once("sleep ").is_some_and(|(_, arg)| arg.starts_with(|c: char| c.is_ascii_digit()));
            if shell_sleep
                || ["sleep(", "sleep_until(", "Instant::now()+", ".elapsed()"].iter().any(|s| code.contains(s))
            {
                violations.push(format!("{}:{}: {}", src.path, i + 1, src.raw[i].trim()));
            }
        }
    }
    assert!(violations.is_empty(), "drive the event and wait for its effect:\n{}", violations.join("\n"));
}

#[test]
fn the_crate_has_source_to_scan() {
    assert!(sources().len() > 40, "the gates found {} files", sources().len());
}

/// The `allow(swallowed-error)` lines in the shipped source. Lower it when one goes; it never rises.
const SWALLOW_ALLOWS: usize = 86;

fn swallow_allows(srcs: &[Source]) -> usize {
    srcs.iter()
        .flat_map(|s| s.allows())
        .filter(|a| a.well_formed && a.rules.iter().any(|r| r == "swallowed-error"))
        .count()
}

#[test]
fn swallow_allows_only_ratchet_down() {
    let n = swallow_allows(sources());
    assert!(
        n <= SWALLOW_ALLOWS,
        "{n} `allow(swallowed-error)` lines, above SWALLOW_ALLOWS = {SWALLOW_ALLOWS}: use `ux::gone` or \
         `ux::best_effort`, or surface the error, instead of adding an allow"
    );
    assert!(
        n >= SWALLOW_ALLOWS,
        "{n} `allow(swallowed-error)` lines, below SWALLOW_ALLOWS = {SWALLOW_ALLOWS}: lower the constant"
    );
}

#[test]
fn the_ratchet_counts_an_added_allow() {
    let one =
        Source::parse("src/x.rs", "// gate: allow(swallowed-error) a\nlet _ = f();\n// gate: allow(dead_code) b\n");
    assert_eq!(swallow_allows(&[one]), 1);
    let two = Source::parse(
        "src/x.rs",
        "// gate: allow(swallowed-error) a\nlet _ = f();\nlet _ = g(); // gate: allow(swallowed-error) b\n",
    );
    assert_eq!(swallow_allows(&[two]), 2);
}

#[test]
fn every_rule_is_named_for_allows() {
    for r in [
        &DEAD_CODE,
        &SWALLOWED_ERROR,
        &RAW_POINTER_HANDLER,
        &FOCUS_BINDING_AS_CONTROL_ROUTE,
        &CURSOR_WITHOUT_HANDLER,
        &HOVER_WITHOUT_HANDLER,
        &LITERAL_COLOUR,
        &KEY_LITERAL,
        &UI_THREAD_IO,
        &RENDER_PURITY,
        &INLINE_CONFIRM,
        &BANNED_COPY_RULE,
        &COPY_CASE,
        &PLURAL_COUNT,
        &SHARED_TEXT_RULE,
        &TRUNCATE_NEEDS_FULL_TEXT,
        &WINDOW_MIN_SIZE,
        &WHOLE_WINDOW_REDRAW,
        &FIXED_SIZE,
        &DESTRUCTIVE_WITHOUT_CONFIRMED,
        &SECRET_BULLETS,
        &RAW_BUTTON,
    ] {
        assert!(RULE_NAMES.contains(&r.name), "{} is missing from RULE_NAMES", r.name);
    }
}

#[test]
fn plural_counts_are_told_from_other_words() {
    for bad in ["{} lines", "{n} lines", "wrong · {tries_left} tries left", "{} entries", "{x.len()} files"] {
        assert!(has_plural_count(bad), "{bad}");
    }
    for ok in [
        "{n} line",
        "${VAR} references work",
        "{x} is ready",
        "{n}s",
        "{n} ms",
        "{name} was",
        "{a} has",
        "{} more",
        "{a} less",
    ] {
        assert!(!has_plural_count(ok), "{ok}");
    }
}

#[test]
fn the_rules_catch_what_they_name() {
    let src = Source::parse(
        "src/x.rs",
        "fn a() { let _ = f(); x.ok(); if let Ok(v) = g() { h(v); } }\n\
         fn render(&mut self) { window.focus(h); el.on_click(move |_, _, _| { cx.spawn(t); }); }\n\
         fn b() { let o = WindowOptions { a: 1 }; k(rgb(1)); if ks.key == \"escape\" {} }\n\
         fn text_field(shown: &str, masked: bool) { d.child(\"•••\"); k(t.expose_for_send()); }\n\
         fn c(_: Confirmed) { s.send(Command::Cancel); }\n\
         fn d() { s.send(Command::Cancel); s.send(Command::CancelledLater); std::fs::remove_dir_all(p); call(\"memory/revert\"); }\n\
         fn e() { el.with_animation(\"x\", a, f); window.refresh(); }\n\
         // Command::Stop in a comment\n\
         const E: Command = Command::Stop;\n\
         fn f() { d.gap(px(4.)).w(gpui::px(2.)).h(zoom::pt(3.)); size(px(1.), px(2.)); }\n",
    );
    let lines = |scan: fn(&Source) -> Vec<Hit>| scan(&src).into_iter().map(|h| h.line).collect::<Vec<_>>();
    assert_eq!(lines(SWALLOWED_ERROR.scan), [1, 1, 1]);
    assert_eq!(lines(RENDER_PURITY.scan), [2]);
    assert_eq!(lines(WINDOW_MIN_SIZE.scan), [3]);
    assert_eq!(lines(WHOLE_WINDOW_REDRAW.scan), [7, 7]);
    assert_eq!(lines(FIXED_SIZE.scan), [10, 10]);
    assert_eq!(lines(LITERAL_COLOUR.scan), [3]);
    assert_eq!(lines(KEY_LITERAL.scan), [3]);
    assert_eq!(lines(RAW_POINTER_HANDLER.scan), [2]);
    assert_eq!(lines(DESTRUCTIVE_WITHOUT_CONFIRMED.scan), [6, 6, 6]);
    assert_eq!(lines(SECRET_BULLETS.scan), [4, 4]);
    let raw = Source::parse("src/views/x.rs", "fn a() { d.child(button(t, \"Save\", true)); let b = rebutton(1); }\n");
    assert_eq!((RAW_BUTTON.scan)(&raw).len(), 1);
    assert!((RAW_BUTTON.scan)(&Source::parse("src/ux/buttons.rs", "fn a() { button(t, \"x\", true); }\n")).is_empty());
    assert_eq!(exposures(&src), [("src/x.rs".to_string(), "text_field".to_string())]);
}

#[test]
fn a_focus_binding_does_not_activate_a_control() {
    let src = Source::parse(
        "src/views/x.rs",
        "let bad = press::KeyRoute::Bind(&mu_front::keymap::WINDOW_FOCUS_DOWN);\n\
         let also_bad = press::KeyRoute::Bind(\n\
             &WINDOW_FOCUS_UP,\n\
         );\n\
         let ok = press::KeyRoute::Bind(&WINDOW_NEXT_TAB);\n\
         let focus_hint = key_hint(&WINDOW_FOCUS_RIGHT);\n\
         // let commented = press::KeyRoute::Bind(&WINDOW_FOCUS_LEFT);\n",
    );
    let lines: Vec<_> = (FOCUS_BINDING_AS_CONTROL_ROUTE.scan)(&src).iter().map(|h| h.line).collect();
    assert_eq!(lines, [1, 2]);
}

#[test]
fn shared_text_must_pass_through_a_sentence() {
    let draw = |path: &str, text: &str| (SHARED_TEXT_RULE.scan)(&Source::parse(path, text)).len();
    let raw = "fn d(b: &Block) { match b { Block::Notice { text, .. } => row(text), _ => {} } }\n";
    let formatted = "fn d(b: &Block) { match b { Block::Notice { text, .. } => row(Sentence::new(text)), _ => {} } }\n";
    assert_eq!(draw("src/views/x.rs", raw), 1);
    assert_eq!(draw("src/views/x.rs", "fn d() { row(retry_notice(1, 2, t, r)); }\n"), 1);
    assert_eq!(draw("src/views/x.rs", formatted), 0);
    assert_eq!(draw("src/views/x.rs", "fn d() { row(sentence(&RECONNECT_NOTICE)); }\n"), 0);
    assert_eq!(draw("src/session.rs", raw), 0, "the model reads shared text raw");
}

#[test]
fn a_literal_gate_on_scenes_sees_a_lowercase_sample() {
    let scene = Source::parse_scoped(
        "src/scenes/x.rs",
        "#[cfg(feature = \"shots\")]\nfn sample() { let n = Note::info(\"mcp:linear is down\"); s.say(\"mcp:linear\"); }\n",
        true,
    );
    assert_eq!((BANNED_COPY_RULE.scan)(&scene).len(), 1);
    assert!(!scene.skipped(2), "a shots item is scanned for copy");
    assert!(Source::parse("src/x.rs", "#[cfg(feature = \"shots\")]\nfn a() {}\n").skipped(2));
}
