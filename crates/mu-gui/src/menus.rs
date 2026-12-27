//! Native menu definitions for macOS and action labels shared with the command palette.
//!
//! An item fires the keymap action of its `(context, name)` (`keys::Run`), so the key it shows is the keymap's
//! own, with the user's `[keys]` overrides. The Edit items are the text engine's standard actions, and the
//! application and window items are the system's (`System`). An item that nothing handles is not in a menu: the
//! test below holds every one to a handler.

use crate::keys::Run;
use crate::ux::copy::term;
use gpui::{Action, App, Global, Menu as NativeMenu, MenuItem as NativeItem, OsAction};
use gpui_component::input;
use mu_front::keymap::Action as KeyAction;

#[derive(Clone, Copy, Debug)]
pub enum Target {
    /// A bind of the keymap.
    Key(&'static str, &'static str),
    /// A standard text action, routed to the focused text.
    Text(Text),
    /// An operation of the system's, carried out by the app (`run_system`).
    System(System),
    /// A slash command of the focused session (`/rename`, `/fork`): the shell sends it, or says there is no session.
    Slash(&'static str),
}

/// What a toggle item reflects: the item shows a check mark while it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    LeftBar,
    RightBar,
    Thinking,
    Expanded,
}

/// The state the check marks show: the active tab's sidebars and the focused session's display switches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    pub left_bar: bool,
    pub right_bar: bool,
    pub thinking: bool,
    pub expanded: bool,
    pub methods: Option<Methods>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Methods {
    pub selected: Option<mu_github::MergeMethod>,
    pub allowed: [bool; 3],
}

impl Marks {
    pub fn on(&self, check: Check) -> bool {
        match check {
            Check::LeftBar => self.left_bar,
            Check::RightBar => self.right_bar,
            Check::Thinking => self.thinking,
            Check::Expanded => self.expanded,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Text {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// What the application and window menus ask of the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    Updates,
    Usage,
    Hide,
    HideOthers,
    ShowAll,
    Minimize,
    Zoom,
    FullScreen,
}

impl System {
    /// The name its `Run` carries, in the `menu` context.
    const fn name(self) -> &'static str {
        match self {
            System::Updates => "updates",
            System::Usage => "usage",
            System::Hide => "hide",
            System::HideOthers => "hide_others",
            System::ShowAll => "show_all",
            System::Minimize => "minimize",
            System::Zoom => "zoom_window",
            System::FullScreen => "full_screen",
        }
    }

    /// The operation a `menu` action names.
    pub fn of(name: &str) -> Option<System> {
        [
            System::Updates,
            System::Usage,
            System::Hide,
            System::HideOthers,
            System::ShowAll,
            System::Minimize,
            System::Zoom,
            System::FullScreen,
        ]
        .into_iter()
        .find(|s| s.name() == name)
    }
}

/// Carries out a system operation: the app's windows and the application itself.
pub fn run_system(op: System, cx: &mut App) {
    match op {
        System::Updates => cx.defer(|cx| {
            if let Some(shell) = crate::windows::active(cx).and_then(|entry| entry.shell()) {
                shell.update(cx, |s, cx| s.software_updates(cx));
            }
        }),
        System::Usage => cx.defer(|cx| {
            if let Some(entry) = crate::windows::active(cx)
                && let Some(shell) = entry.shell()
            {
                crate::ux::gone::window(&entry.handle, cx, |_, window, cx| {
                    shell.update(cx, |shell, cx| shell.show_usage(window, cx));
                });
            }
        }),
        System::Hide => cx.hide(),
        System::HideOthers => cx.hide_other_apps(),
        System::ShowAll => cx.unhide_other_apps(),
        System::Minimize | System::Zoom | System::FullScreen => {
            if let Some(window) = cx.active_window() {
                // gate: allow(swallowed-error) the active window closed under the menu: nothing is left to minimise
                let _ = window.update(cx, |_, window, _| match op {
                    System::Minimize => window.minimize_window(),
                    System::Zoom => window.zoom_window(),
                    _ => window.toggle_fullscreen(),
                });
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub label: &'static str,
    pub target: Target,
    /// A hairline above the item.
    pub separator: bool,
    /// The switch the item toggles, shown as a check mark while on.
    pub check: Option<Check>,
}

impl Item {
    const fn checked(self, check: Check) -> Self {
        Item { check: Some(check), ..self }
    }

    /// Whether the item shows a check mark with `marks`.
    pub fn is_checked(&self, marks: &Marks) -> bool {
        self.check.is_some_and(|c| marks.on(c))
    }
}

const fn i(label: &'static str, target: Target) -> Item {
    Item { label, target, separator: false, check: None }
}

/// The same item with a separator above it.
const fn s(label: &'static str, target: Target) -> Item {
    Item { label, target, separator: true, check: None }
}

const fn k(ctx: &'static str, name: &'static str) -> Target {
    Target::Key(ctx, name)
}

const fn key_action(action: KeyAction) -> Target {
    let bind = action.bind();
    k(bind.ctx, bind.name)
}

#[derive(Clone, Copy, Debug)]
pub struct Menu {
    pub title: &'static str,
    pub items: &'static [Item],
}

pub(crate) const PR_ITEMS: &[Item] = &[
    i("Show Pull Request", k("window", "show_pr")),
    i("Back to Session Pull Request", k("pr", "back")),
    i("Show Pull Request Files", key_action(KeyAction::PrFiles)),
    s("Merge Pull Request", k("pr", "merge")),
    i("Merge Options", k("pr", "merge_options")),
    i("Squash and Merge", k("pr", "method_squash")),
    i("Create a Merge Commit", k("pr", "method_merge")),
    i("Rebase and Merge", k("pr", "method_rebase")),
    i("Edit Merge Commit Title", k("pr", "commit_title")),
    i("Edit Merge Commit Message", k("pr", "commit_message")),
    i("Toggle Auto-Merge", k("pr", "auto_merge")),
    i("Delete Branch After Merge", k("pr", "delete_after")),
    i("Delete Branch…", k("pr", "delete_branch")),
    i("Update Branch", k("pr", "update_branch")),
    i("Reopen Pull Request", k("pr", "reopen")),
    i("Convert to Draft", k("pr", "draft")),
    i("Edit Pull Request…", k("pr", "edit")),
    i("Merge Stack", k("pr", "merge_stack")),
    i("Close Pull Request", k("pr", "close")),
    i("Mark Pull Request Ready for Review", k("pr", "ready")),
    i("Re-run Failed Checks", k("pr", "rerun")),
    i("Send Selected Check, Comment or Thread to Agent", k("pr", "send")),
    i("Rebase Stack", k("pr", "rebase_stack")),
    s("Open Pull Request or Selected Link", k("pr", "open")),
    i("Refresh Pull Request", k("pr", "refresh")),
    i("Copy Pull Request URL", k("pr", "copy_url")),
    i("Toggle Selected Fold", k("pr", "toggle_passing")),
    i("Toggle Selected Check Log", k("pr", "check_log")),
    i("Activate Selected Pull Request Control", k("pr", "activate")),
    s("Write Conversation Comment", k("pr", "conversation")),
    i("Edit Selected Comment", k("pr", "edit_comment")),
    i("Delete Selected Comment", k("pr", "delete_comment")),
    i("Reply to Selected Review Thread", k("pr", "reply")),
    i("Resolve or Reopen Selected Review Thread", k("pr", "resolve")),
    i("Send Unresolved Review Threads to Agent", k("pr", "send_review")),
    i("Dismiss Selected Review", k("pr", "dismiss_review")),
    i("Post Pull Request Comment", k("pr_write", "post")),
    i("Cancel Pull Request Comment", k("pr_write", "cancel")),
];

pub(crate) const PR_DIFF_ITEMS: &[Item] = &[
    i("Load Diff", key_action(KeyAction::PrDiffSelect)),
    i("Switch Between Files and Diff", key_action(KeyAction::PrDiffFocus)),
    i("Move Up in PR Diff", key_action(KeyAction::PrDiffUp)),
    i("Move Down in PR Diff", key_action(KeyAction::PrDiffDown)),
    s("Mark PR File Viewed or Unviewed", key_action(KeyAction::PrDiffViewed)),
    i("Cycle PR Diff Scope", key_action(KeyAction::PrDiffScope)),
    i("Previous Commit", key_action(KeyAction::PrDiffPrevCommit)),
    i("Next Commit", key_action(KeyAction::PrDiffNextCommit)),
    s("Next Review Thread", key_action(KeyAction::PrDiffNextThread)),
    i("Previous Review Thread", key_action(KeyAction::PrDiffPrevThread)),
    i("Fold or Unfold in PR Diff", key_action(KeyAction::PrDiffFold)),
    s("Open PR File on GitHub", key_action(KeyAction::PrDiffOpen)),
    i("Close PR Diff", key_action(KeyAction::PrDiffClose)),
    s("Comment on Selected Lines", key_action(KeyAction::PrDiffComment)),
    i("Toggle Diff Range Selection", key_action(KeyAction::PrDiffRange)),
    i("Extend Diff Selection Up", key_action(KeyAction::PrDiffRangeUp)),
    i("Extend Diff Selection Down", key_action(KeyAction::PrDiffRangeDown)),
    i("Reply to Diff Thread", key_action(KeyAction::PrDiffReply)),
    i("Resolve or Reopen Diff Thread", key_action(KeyAction::PrDiffResolve)),
    s("Write Review Summary", key_action(KeyAction::PrDiffReview)),
    i("Choose Approve", key_action(KeyAction::PrDiffApprove)),
    i("Choose Request Changes", key_action(KeyAction::PrDiffRequestChanges)),
    i("Choose Comment", key_action(KeyAction::PrDiffReviewComment)),
    i("Post Draft or Submit Review", key_action(KeyAction::PrDiffWrite)),
    i("Cancel Review Editor", key_action(KeyAction::PrDiffCancelWrite)),
    i("Edit Pending Comment", key_action(KeyAction::PrDiffEditComment)),
    i("Delete Pending Comment", key_action(KeyAction::PrDiffDeleteComment)),
    i("Comment on File", key_action(KeyAction::PrDiffFileComment)),
    i("Discard Pending Review", key_action(KeyAction::PrDiffDiscard)),
    s("Filter PR Files", key_action(KeyAction::PrDiffFilter)),
    i("Find in PR Diff", key_action(KeyAction::PrDiffFind)),
    i("Toggle Split Diff View", key_action(KeyAction::PrDiffSplit)),
    i("Toggle Ignore Whitespace", key_action(KeyAction::PrDiffWhitespace)),
    i("Copy Selected Diff Lines", key_action(KeyAction::PrDiffCopy)),
    i("Previous PR File", key_action(KeyAction::PrDiffPrevFile)),
    i("Next PR File", key_action(KeyAction::PrDiffNextFile)),
];

pub const MENUS: &[Menu] = &[
    Menu {
        title: "mu",
        items: &[
            i("Settings…", k("window", "settings")),
            i("Software Updates…", Target::System(System::Updates)),
            i("Switch Profile…", k("window", "switch_profile")),
            i("Usage", Target::System(System::Usage)),
            s("Hide mu", Target::System(System::Hide)),
            i("Hide Others", Target::System(System::HideOthers)),
            i("Show All", Target::System(System::ShowAll)),
            s("Quit mu", k("window", "quit")),
        ],
    },
    Menu {
        title: "File",
        items: &[
            i("New Window", k("window", "new_window")),
            i("New Window with Profile…", k("window", "new_window_profile")),
            s("New Tab", k("window", "new_tab")),
            s("Close Tile", k("window", "close_tile")),
            i("Close Tab", k("window", "close_tab")),
            i("Close Window", k("window", "close_window")),
        ],
    },
    Menu {
        title: "Edit",
        items: &[
            i("Undo", Target::Text(Text::Undo)),
            i("Redo", Target::Text(Text::Redo)),
            s("Cut", Target::Text(Text::Cut)),
            i("Copy", Target::Text(Text::Copy)),
            i("Paste", Target::Text(Text::Paste)),
            i("Select All", Target::Text(Text::SelectAll)),
        ],
    },
    Menu {
        title: "View",
        items: &[
            i(term::AGENT_PALETTE, k("window", "agent_palette")),
            i(term::PALETTE, k("window", "full_palette")),
            s("Toggle Left Sidebar", k("window", "toggle_left_bar")).checked(Check::LeftBar),
            i("Focus Left Sidebar", k("window", "focus_left_bar")),
            i("Toggle Right Sidebar", k("window", "toggle_right_bar")).checked(Check::RightBar),
            i("Focus Right Sidebar", k("window", "focus_right_bar")),
            s("Open View…", k("window", "open_view")),
            i("Pull Requests", k("window", "show_pull_requests")),
            i("Pin View to Session", k("window", "pin_view")),
            i("Zoom Tile", k("window", "zoom")),
            s("Zoom In", k("window", "zoom_in")),
            i("Zoom Out", k("window", "zoom_out")),
            i("Actual Size", k("window", "zoom_reset")),
            s("Show Thinking", k("chat", "toggle_thinking")).checked(Check::Thinking),
            i("Expand Tool Output", k("chat", "toggle_expanded")).checked(Check::Expanded),
            s("Enter Full Screen", Target::System(System::FullScreen)),
        ],
    },
    Menu {
        title: "Session",
        items: &[
            i("Stop Turn", k("chat", "abort")),
            i("Abort & Retry Request", k("chat", "restart_request")),
            i("Stop Agent", k("window", "stop_agent")),
            i("Archive or Unarchive Session", k("window", "archive_session")),
            i("Rename Session…", Target::Slash("rename")),
            i("Fork Session", Target::Slash("fork")),
            i("Choose Model…", k("chat", "model_picker")),
            i("Choose Permission Mode…", k("chat", "mode_picker")),
            i("Choose Folder…", k("chat", "folder_picker")),
            i("Choose Host…", k("chat", "host_picker")),
            i("Quote from Transcript", k("chat", "reply")),
            s("Cycle Thinking Level", k("chat", "cycle_thinking")),
            s("Jump to Next Request", k("window", "next_request")),
        ],
    },
    Menu { title: "Pull Request", items: PR_ITEMS },
    Menu { title: "PR Diff", items: PR_DIFF_ITEMS },
    Menu {
        title: "Window",
        items: &[
            i("Minimize", Target::System(System::Minimize)),
            i("Zoom", k("window", "zoom_window")),
            s("Next Window", k("window", "next_window")),
            s("New Session", k("window", "split")),
            i("Split Right", k("window", "split_right")),
            i("Split Down", k("window", "split_down")),
            s("Focus Next Tile", k("window", "focus_next")),
            i("Focus Previous Tile", k("window", "focus_prev")),
            s("Next Tab", k("window", "next_tab")),
            i("Previous Tab", k("window", "prev_tab")),
            i("Rename Tab…", k("window", "rename_tab")),
            s("Save Layout…", k("window", "save_layout")),
            i("Switch Layout…", k("window", "switch_layout")),
        ],
    },
];

/// Sets the macOS menu bar from `MENUS`, with the check marks `marks` says. Call after `keys::install`: the menu
/// shows the first binding of each action, and GPUI matches an action against the bindings made so far. Call it
/// again when the marks change.
pub fn set_menus(cx: &mut App, marks: Marks) {
    cx.set_global(Shown(marks));
    cx.set_menus(
        MENUS.iter().map(|m| NativeMenu::new(m.title).items(m.items.iter().flat_map(|i| native_item(i, &marks)))),
    );
}

/// Sets the menu bar when it does not show `marks` already: every window says what its menus should show, and the
/// bar is the app's one.
pub fn show(cx: &mut App, marks: Marks) {
    if cx.try_global::<Shown>().is_none_or(|s| s.0 != marks) {
        set_menus(cx, marks);
    }
}

/// The check marks the menu bar shows now.
struct Shown(Marks);

impl Global for Shown {}

#[cfg(test)]
pub fn shown(cx: &App) -> Option<Marks> {
    cx.try_global::<Shown>().map(|s| s.0)
}

/// The slash command a `menu` action named `name` sends, as typed: one that takes an argument ends with a space.
pub fn slash_text(name: &str) -> Option<String> {
    let known = MENUS.iter().flat_map(|m| m.items).any(|i| matches!(i.target, Target::Slash(n) if n == name));
    let cmd = mu_front::commands::find(name).filter(|_| known)?;
    Some(if cmd.needs_arg { format!("/{name} ") } else { format!("/{name}") })
}

fn native_item(item: &Item, marks: &Marks) -> Vec<NativeItem> {
    use mu_github::MergeMethod;
    const METHODS: [(&str, MergeMethod); 3] = [
        ("method_squash", MergeMethod::Squash),
        ("method_merge", MergeMethod::Merge),
        ("method_rebase", MergeMethod::Rebase),
    ];
    if let Target::Key("pr", name) = item.target {
        if name == "method_squash" {
            let items = METHODS.into_iter().enumerate().filter_map(|(idx, (name, method))| {
                if marks.methods.is_some_and(|m| !m.allowed[idx]) {
                    return None;
                }
                let item = PR_ITEMS.iter().find(|item| matches!(item.target, Target::Key("pr", n) if n == name))?;
                let (action, os_action) = action_of(item.target);
                Some(NativeItem::Action {
                    name: item.label.into(),
                    action,
                    os_action,
                    checked: marks.methods.is_some_and(|m| m.selected == Some(method)),
                    disabled: false,
                })
            });
            return vec![NativeItem::Submenu(NativeMenu::new("Merge Method").items(items))];
        }
        if name.starts_with("method_") {
            return Vec::new();
        }
    }
    let mut out = vec![];
    if item.separator {
        out.push(NativeItem::Separator);
    }
    let (action, os_action) = action_of(item.target);
    let checked = item.is_checked(marks);
    out.push(NativeItem::Action { name: item.label.into(), action, os_action, checked, disabled: false });
    out
}

/// What an item runs.
fn action_of(target: Target) -> (Box<dyn Action>, Option<OsAction>) {
    match target {
        Target::Key(ctx, name) => (Box::new(Run { ctx, name }), None),
        Target::Text(t) => match t {
            Text::Undo => (Box::new(input::Undo), Some(OsAction::Undo)),
            Text::Redo => (Box::new(input::Redo), Some(OsAction::Redo)),
            Text::Cut => (Box::new(input::Cut), Some(OsAction::Cut)),
            Text::Copy => (Box::new(input::Copy), Some(OsAction::Copy)),
            Text::Paste => (Box::new(input::Paste), Some(OsAction::Paste)),
            Text::SelectAll => (Box::new(input::SelectAll), Some(OsAction::SelectAll)),
        },
        Target::System(op) => (Box::new(Run { ctx: "menu", name: op.name() }), None),
        Target::Slash(name) => (Box::new(Run { ctx: "menu", name }), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys;
    use mu_front::keymap;

    #[test]
    fn every_keymap_item_is_a_bind_of_the_keymap() {
        let binds: Vec<(&str, &str)> = keymap::all().map(|b| (b.ctx, b.name)).collect();
        for m in MENUS {
            for item in m.items {
                if let Target::Key(ctx, name) = item.target {
                    assert!(binds.contains(&(ctx, name)), "{} runs {ctx}/{name}, which the keymap lacks", item.label);
                }
            }
        }
    }

    /// No item is a stub: each one's action has a handler (`keys::handled`), and a system item's is `run_system`.
    #[test]
    fn every_menu_item_has_a_handler() {
        for m in MENUS {
            for item in m.items {
                match item.target {
                    Target::Key(ctx, name) => {
                        assert!(keys::handled(ctx, name), "{} / {}: {ctx}.{name} has no handler", m.title, item.label)
                    }
                    Target::System(op) => assert_eq!(System::of(op.name()), Some(op)),
                    Target::Slash(name) => {
                        assert!(slash_text(name).is_some(), "{}: /{name} is not a command", item.label)
                    }
                    Target::Text(_) => {}
                }
            }
        }
    }

    /// Every non-OS-hide menu item (keyed action or app/window system op) is reachable from the command palette.
    #[test]
    fn every_menu_action_is_in_the_command_palette() {
        let km = keys::defaults();
        let items = crate::palette::actions_for(&km, true, true);
        let in_palette = |ctx: &str, name: &str| {
            items
                .iter()
                .any(|it| matches!(it, crate::palette::Item::Action { ctx: c, name: n, .. } if *c == ctx && *n == name))
        };
        for m in MENUS {
            for item in m.items {
                match item.target {
                    Target::Key(ctx, name) => {
                        assert!(
                            in_palette(ctx, name),
                            "{} / {} ({ctx}.{name}) missing from palette",
                            m.title,
                            item.label
                        );
                    }
                    Target::System(System::Hide | System::HideOthers | System::ShowAll | System::Zoom) => {}
                    Target::System(op) => {
                        assert!(
                            in_palette("menu", op.name()),
                            "{} / {} (menu.{}) missing from palette",
                            m.title,
                            item.label,
                            op.name()
                        );
                    }
                    Target::Slash(name) => {
                        assert!(
                            crate::palette::APP_COMMANDS.contains(&name),
                            "{} / {} (/{name}) missing from APP_COMMANDS",
                            m.title,
                            item.label
                        );
                    }
                    Target::Text(_) => {}
                }
            }
        }
    }

    #[test]
    fn a_menu_runs_each_action_once_and_labels_are_unique_per_menu() {
        for m in MENUS {
            let mut seen = std::collections::HashSet::new();
            for item in m.items {
                assert!(seen.insert(item.label), "{} twice in {}", item.label, m.title);
            }
        }
        let keyed: Vec<_> = MENUS
            .iter()
            .flat_map(|m| m.items)
            .filter_map(|i| if let Target::Key(c, n) = i.target { Some((c, n)) } else { None })
            .collect();
        let unique: std::collections::HashSet<_> = keyed.iter().collect();
        assert_eq!(keyed.len(), unique.len(), "an action is in two menus");
    }
}
