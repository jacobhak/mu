//! Check the desktop registries themselves, not a second list of expected desktop actions.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use syn::{Expr, Item, Lit};

use crate::capability::ui_test_methods;

fn gui(file: &str) -> Vec<Item> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/mu-gui/src").join(file);
    syn::parse_file(&fs::read_to_string(path).unwrap()).unwrap().items
}

fn front(file: &str) -> Vec<Item> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/mu-front/src").join(file);
    syn::parse_file(&fs::read_to_string(path).unwrap()).unwrap().items
}

fn strings(items: &[Item], name: &str) -> BTreeSet<String> {
    let expr = items
        .iter()
        .find_map(|i| match i {
            Item::Const(c) if c.ident == name => Some(c.expr.as_ref()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing desktop registry {name}"));
    let expr = if let Expr::Reference(r) = expr { &*r.expr } else { expr };
    let Expr::Array(a) = expr else { panic!("expected an array for {name}") };
    assert!(!a.elems.is_empty());
    a.elems
        .iter()
        .map(|e| {
            let Expr::Lit(l) = e else { panic!("expected literals in {name}") };
            let Lit::Str(s) = &l.lit else { panic!("expected strings in {name}") };
            s.value()
        })
        .collect()
}

fn variants(items: &[Item], name: &str, prefix: &str) -> BTreeSet<String> {
    let e = items
        .iter()
        .find_map(|i| match i {
            Item::Enum(e) if e.ident == name => Some(e),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing desktop enum {name}"));
    assert!(!e.variants.is_empty());
    e.variants.iter().map(|v| format!("{prefix}.{}", v.ident)).collect()
}

fn desktop() -> BTreeSet<String> {
    let keys = gui("keys.rs");
    let contexts = strings(&keys, "CONTEXTS");
    let mut ids = BTreeSet::new();
    for ctx in contexts {
        let actions = mu_front::keymap::all().filter(|b| b.ctx == ctx).map(|b| format!("{ctx}.{}", b.name));
        let before = ids.len();
        ids.extend(actions);
        assert!(ids.len() > before, "no registered actions for desktop context {ctx}");
    }
    let menus = gui("menus.rs");
    let palette = gui("palette.rs");
    ids.extend(strings(&palette, "APP_COMMANDS").into_iter().map(|s| format!("/{s}")));
    ids.extend(variants(&palette, "Kind", "picker"));
    ids.extend(variants(&palette, "Outcome", "palette"));
    let composer = gui("views/composer.rs");
    ids.extend(variants(&composer, "ComposerEvent", "composer"));
    ids.extend(variants(&composer, "Chip", "chip"));
    ids.extend(variants(&gui("views/agents.rs"), "Outcome", "agents"));
    ids.extend(variants(&gui("views/jobs.rs"), "Outcome", "job"));
    ids.extend(variants(&gui("views/memory.rs"), "Outcome", "memory"));
    ids.extend(variants(&gui("tile_views.rs"), "TileEvent", "tile"));
    let pr = gui("pr_panel.rs");
    ids.extend(variants(&pr, "Command", "panel"));
    ids.extend(variants(&pr, "PrEvent", "github"));
    ids.extend(variants(&gui("pr_panel/edit.rs"), "Command", "prEdit"));
    ids.extend(variants(&gui("pr_diff/form.rs"), "Command", "prForm"));
    ids.extend(variants(&menus, "System", "system"));
    ids.extend(variants(&menus, "Text", "text"));
    ids.extend(variants(&keys, "UsageAction", "usage"));
    ids.extend(variants(&gui("shell.rs"), "ViewKind", "view"));
    ids.extend(variants(&gui("session.rs"), "SessionEvent", "session"));
    let dock = gui("views/dock.rs");
    ids.extend(variants(&dock, "Dock", "dock"));
    ids.extend(variants(&dock, "ApproveStep", "approval"));
    ids.extend(variants(&gui("setup.rs"), "Start", "setup"));
    ids.extend(variants(&gui("setup/mcp_panel.rs"), "Action", "mcp"));
    ids.extend(variants(&gui("updates.rs"), "Action", "updates"));
    ids.extend(variants(&gui("views/settings/mod.rs"), "Pane", "settings"));
    let transcript = gui("views/transcript.rs");
    ids.extend(variants(&front("live_jobs.rs"), "FoldDepth", "depth"));
    ids.extend(variants(&transcript, "What", "transcript"));
    ids.extend(variants(&gui("views/transcript/outline.rs"), "RowKind", "row"));
    ids
}

fn app_symbols() -> BTreeSet<String> {
    let mut symbols = BTreeSet::new();
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../App/Sources");
    for entry in fs::read_dir(sources).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "swift") {
            continue;
        }
        let file = path.file_stem().unwrap().to_str().unwrap();
        for line in fs::read_to_string(&path).unwrap().lines() {
            let mut words = line.split_whitespace().peekable();
            while matches!(words.peek(), Some(&"@objc" | &"override" | &"private" | &"static" | &"final")) {
                words.next();
            }
            if matches!(words.next(), Some("func" | "class"))
                && let Some(word) = words.next()
            {
                let name = word.split(['(', ':', '<']).next().unwrap();
                symbols.insert(format!("{file}.{name}"));
            }
        }
    }
    symbols
}

fn check(
    matrix: &str,
    mut desktop: BTreeSet<String>,
    symbols: &BTreeSet<String>,
    ui_tests: &BTreeSet<String>,
) -> Result<(), String> {
    let mut errors = Vec::new();
    let mut commands = BTreeMap::new();
    for line in matrix.lines().filter(|line| line.starts_with('|')).skip(2) {
        let fields: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
        let [ids, mobile, detail] = fields.as_slice() else { return Err(format!("invalid parity row: {line}")) };
        let excluded = *mobile == "excluded";
        let has_test = ui_tests.contains(*mobile);
        if ids.is_empty()
            || detail.split_whitespace().count() < 4
            || (!excluded && !has_test && !symbols.contains(*mobile))
        {
            errors.push(format!("missing iOS implementation, UI test or specific explanation: {line}"));
        }
        for id in ids.split_whitespace() {
            if !desktop.remove(id) {
                errors.push(format!("unknown, duplicate or obsolete desktop id: {id}"));
            }
            if let Some(cmd) = id.strip_prefix('/') {
                commands.insert(cmd, !excluded);
            }
            if (id.starts_with("depth.")
                || id.starts_with("transcript.")
                || id.starts_with("row.")
                || matches!(id, "chat.toggle_expanded" | "chat.toggle_thinking" | "reply.fold"))
                && !(has_test
                    && (mobile.starts_with("ConversationFlowUITests.test")
                        || mobile.starts_with("ConversationFlowArtifactsUnitTests.test")))
            {
                errors.push(format!(
                    "{id} requires a conversation UI or artifact unit test; folding cannot be excluded"
                ));
            }
        }
    }
    for item in crate::conversation::builtin_suggestions() {
        if let Some(available) = commands.remove(item.name.as_str())
            && available != item.available
        {
            errors.push(format!("/{} availability disagrees with the mobile command dispatcher", item.name));
        }
    }
    for (name, available) in commands {
        if available {
            errors.push(format!("/{name} missing from the mobile command dispatcher"));
        }
    }
    errors.extend(desktop.iter().map(|id| format!("unclassified desktop feature: {id}")));
    if errors.is_empty() { Ok(()) } else { Err(errors.join("\n")) }
}

#[test]
fn progress_uses_indicators_not_changing_labels() {
    let mut violations = Vec::new();
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../App/Sources");
    for entry in fs::read_dir(sources).unwrap() {
        let path = entry.unwrap().path();
        if !path.extension().is_some_and(|ext| ext == "swift") {
            continue;
        }
        for (index, line) in fs::read_to_string(&path).unwrap().lines().enumerate() {
            for literal in line.split('"').skip(1).step_by(2) {
                let Some(text) = literal.strip_suffix('…').or_else(|| literal.strip_suffix("...")) else { continue };
                if text.split_whitespace().next().is_some_and(|word| word.ends_with("ing")) {
                    violations.push(format!("{}:{}: {literal}", path.display(), index + 1));
                }
            }
        }
    }
    assert!(violations.is_empty(), "Keep labels stable and use a spinner:\n{}", violations.join("\n"));
}

#[test]
fn views_use_themed_colors() {
    const SYSTEM: &[&str] =
        &["label", "secondaryLabel", "tertiaryLabel", "placeholderText", "separator", "accentColor"];
    const UNTHEMED: &[&str] = &[
        "UILabel()",
        "UITextView()",
        ": UITableViewController",
        ".borderedProminent()",
        "Configuration.gray()",
        ".roundedRect",
    ];
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../App/Sources");
    let mut violations = Vec::new();
    for entry in fs::read_dir(sources).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|ext| ext != "swift") || path.ends_with("Theme.swift") {
            continue;
        }
        for (index, line) in fs::read_to_string(&path).unwrap().lines().enumerate() {
            let system = line.match_indices('.').any(|(at, _)| {
                let word: String = line[at + 1..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
                let member = line[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || ")]?_".contains(c));
                let color = !member || line[..at].ends_with("UIColor") || line[..at].ends_with("Color");
                let background = word.ends_with("Background") || word.ends_with("Fill");
                let named = ["Red", "Green", "Orange", "Yellow", "Blue", "Purple", "Teal", "Indigo", "Gray"]
                    .iter()
                    .any(|hue| word.strip_prefix("system").is_some_and(|rest| rest.starts_with(hue)));
                color
                    && (SYSTEM.contains(&word.as_str())
                        || named
                        || word.to_lowercase().contains("system") && background)
            });
            let content = (line.contains("ContentConfiguration()") || line.contains("UIListContentConfiguration."))
                && !line.contains(".themed()");
            if system || content || UNTHEMED.iter().any(|token| line.contains(token)) {
                violations.push(format!("{}:{}: {}", path.display(), index + 1, line.trim()));
            }
        }
    }
    assert!(violations.is_empty(), "Use the roles and helpers in Theme.swift:\n{}", violations.join("\n"));
}

const MATRIX: &str = include_str!("../../../docs/design/ios-actions.md");

#[test]
fn desktop_actions_have_a_specific_mobile_mapping() {
    if let Err(errors) = check(MATRIX, desktop(), &app_symbols(), &ui_test_methods()) {
        panic!("Update docs/design/ios-actions.md:\n{errors}");
    }
}

#[test]
fn new_actions_and_fold_exceptions_fail_closed() {
    let mut ids = desktop();
    ids.insert("chat.new_action".into());
    let ui_tests = ui_test_methods();
    let symbols = app_symbols();
    for replacement in ["excluded", "SessionViewController.toggleFold", "ConversationFlowUITests.testMissing"] {
        let bad = MATRIX.replace(
            "reply.fold transcript.Tool | ConversationFlowUITests.testNotesConversation",
            &format!("reply.fold transcript.Tool | {replacement}"),
        );
        let errors = check(&bad, ids.clone(), &symbols, &ui_tests).unwrap_err();
        assert!(errors.contains("unclassified desktop feature: chat.new_action"));
        assert!(errors.contains("reply.fold requires a conversation UI or artifact unit test"), "{errors}");
    }
}
