//! A tool call waiting for approval: first how much to allow, then where to remember it.

use tokio::sync::oneshot;

use crate::dialogs::Said;
use crate::keymap::{self, Keymap};
use crate::keys::{Key, KeyCode, Mods};
use crate::select::{Hint, Item, Select, SelectResult};
use mu_base::permissions::{ApprovalDecision, ApprovalRequest, ApprovalScope, SecretRequest};

pub struct ApproveState {
    req: ApprovalRequest,
    /// The question on screen; `None` only while it is being answered.
    step: Option<Step>,
    /// A note typed at the width step, carried into the scope step.
    note: Option<String>,
    reply: Option<oneshot::Sender<ApprovalDecision>>,
    said: Option<Said>,
}

/// Which question the dialog is on.
enum Step {
    /// How much: this once, one of the grant's widths, or a pattern typed by hand.
    Width(Select),
    /// The pattern being typed.
    Pattern(Select),
    /// Where to remember the patterns picked above.
    Scope { patterns: Vec<String>, sel: Select },
    /// One-time command secret entry.
    Secret(Select),
}

impl ApproveState {
    pub fn new(req: ApprovalRequest, reply: oneshot::Sender<ApprovalDecision>) -> Self {
        let step = if let Some(secret) = &req.secret {
            Step::Secret(Self::secret_picker(&req, secret))
        } else {
            Step::Width(Self::width_picker(&req))
        };
        Self { req, step: Some(step), note: None, reply: Some(reply), said: None }
    }

    fn secret_picker(req: &ApprovalRequest, secret: &SecretRequest) -> Select {
        let mut context = String::new();
        if let Some(from) = &req.from {
            context.push_str(&format!("from {}\n", approval_literal(from, false)));
        }
        if !secret.host.is_empty() {
            context.push_str(&format!("Host: {}\n", approval_literal(&secret.host, false)));
        }
        context.push_str(&format!("Working directory: {}\n\n", approval_literal(&secret.cwd, false)));
        context.push_str("Command:\n");
        context.push_str(&approval_literal(&req.body, true));
        context.push_str(&format!("\n\nPassed as {} for this run only. Not saved in chat.", secret.env));
        Select::new("Run with a secret?", Vec::new())
            .context(&context)
            .free_text(&approval_literal(&secret.label, false))
            .masked()
            .edit_text("")
            .hint(
                Hint::of(&[("Enter", "run once")])
                    .then_action(&keymap::SELECT_CANCEL, "cancel")
                    .then_action(&keymap::SELECT_CONTEXT_UP, "up")
                    .then_action(&keymap::SELECT_CONTEXT_DOWN, "down"),
            )
    }

    /// The widths on offer: the exact grant, then each named one above it.
    pub fn widths(req: &ApprovalRequest) -> Vec<(String, Vec<String>)> {
        let Some(g) = &req.grant else { return Vec::new() };
        let mut out = Vec::new();
        if g.patterns == ["*"] {
            out.push((format!("every call of {}", g.tool), g.patterns.clone()));
        } else if !g.patterns.is_empty() {
            out.push(("what it asked for".to_string(), g.patterns.clone()));
        }
        out.extend(g.wider.iter().map(|w| (w.label.clone(), w.patterns.clone())));
        out
    }

    /// What the request is about: where it came from, why it asks, and what it would do.
    fn context(req: &ApprovalRequest) -> String {
        let mut context = String::new();
        if let Some(from) = &req.from {
            context.push_str(&format!("from {from}\n"));
        }
        context.push_str(&req.reason);
        context.push_str("\n\n");
        context.push_str(&truncated(&req.body));
        context
    }

    /// First step: how much to allow. The widths are landmarks, not every directory, so the list
    /// stays short however deep the path is.
    fn width_picker(req: &ApprovalRequest) -> Select {
        let widths = Self::widths(req);
        let yes = if req.models.is_empty() { "Yes, just this once" } else { "Yes" };
        let mut items = vec![Item { label: yes.into(), detail: String::new() }];
        items.extend(req.models.iter().map(|m| Item { label: m.label.clone(), detail: m.detail.clone() }));
        for (label, patterns) in &widths {
            items.push(Item { label: format!("For {label}"), detail: patterns.join(", ") });
        }
        items.push(Item { label: "No".into(), detail: String::new() });
        let pick = format!("1–{}", items.len());
        let keys = if widths.is_empty() && req.models.is_empty() {
            Hint::of(&[("y", "yes"), ("n", "no"), ("Enter", "choose"), ("Tab/→", "note")])
        } else if widths.is_empty() {
            Hint::of(&[("y", "yes"), ("n", "no")]).then(&pick, "pick").then("Enter", "choose").then("Tab/→", "note")
        } else {
            Hint::of(&[("y", "yes"), ("n", "no")])
                .then(&pick, "pick")
                .then_action(&keymap::OVERLAY_PATTERN, "type a pattern")
                .then("Enter", "choose")
                .then("Tab/→", "note")
        };
        let hint = keys.then_action(&keymap::SELECT_CANCEL, "cancel");
        Select::new(&req.title, items).context(&Self::context(req)).notes().described().hint(hint)
    }

    /// The typed pattern, prefilled with the directory width so it only has to be trimmed.
    fn pattern_picker(&self) -> Select {
        let widths = Self::widths(&self.req);
        let prefill = widths.get(1).or_else(|| widths.first()).map(|(_, p)| p.join(", ")).unwrap_or_default();
        Select::new("Pattern to remember", Vec::new())
            .free_text("pattern")
            .edit_text(&prefill)
            .back_keys(true)
            .hint(Hint::of(&[("Enter", "saves what you type")]).then_action(&keymap::SELECT_CANCEL, "goes back"))
    }

    /// Second step: where to remember the patterns.
    fn scope_picker(&self, patterns: &[String], km: &Keymap) -> Select {
        let items = ["This session", "In this project", "Everywhere", "No"]
            .into_iter()
            .map(|label| Item { label: label.into(), detail: String::new() })
            .collect();
        Select::new(&format!("Remember {} for", patterns.join(", ")), items)
            .context(&format!("{} goes back to the widths.", km.label(&keymap::SELECT_CANCEL)))
            .notes()
            .note_text(self.note.as_deref().unwrap_or(""))
            .back_keys(true)
            .hint(
                Hint::of(&[("1–3", "pick"), ("Enter", "choose"), ("Tab/→", "note")])
                    .then_action(&keymap::SELECT_CANCEL, "back"),
            )
    }

    /// The picker on screen, whichever step it is.
    pub fn select(&self) -> &Select {
        match self.step.as_ref().expect("an approval dialog always has a step") {
            Step::Width(sel) | Step::Pattern(sel) | Step::Secret(sel) => sel,
            Step::Scope { sel, .. } => sel,
        }
    }

    pub fn select_mut(&mut self) -> &mut Select {
        match self.step.as_mut().expect("an approval dialog always has a step") {
            Step::Width(sel) | Step::Pattern(sel) | Step::Secret(sel) => sel,
            Step::Scope { sel, .. } => sel,
        }
    }

    /// Replies, and keeps what it said for `key`. The dialog is over once `reply` is gone.
    fn answer(mut self, decision: ApprovalDecision) -> Option<Self> {
        if let Some(r) = self.reply.take() {
            self.said = Some(Said {
                approval: true,
                summary: self.req.title.clone(),
                answer: mu_base::events::decision_line(&decision),
            });
            let _ = r.send(decision);
        }
        Some(self)
    }

    /// Handles one key. The dialog is `None` once the request is answered, with what it answered.
    pub fn key(self, k: Key, km: &Keymap) -> (Option<Self>, Option<Said>) {
        match self.on_key(k, km) {
            Some(mut done) if done.reply.is_none() => (None, done.said.take()),
            open => (open, None),
        }
    }

    fn on_key(mut self, k: Key, km: &Keymap) -> Option<Self> {
        let step = self.step.take().expect("an approval dialog always has a step");
        match step {
            Step::Width(sel) => self.width_key(k, sel, km),
            Step::Pattern(sel) => self.pattern_key(k, sel, km),
            Step::Scope { patterns, sel } => self.scope_key(k, patterns, sel, km),
            Step::Secret(sel) => self.secret_key(k, sel, km),
        }
    }

    fn width_key(mut self, k: Key, mut sel: Select, km: &Keymap) -> Option<Self> {
        let widths = Self::widths(&self.req);
        // Shortcuts move the highlight rather than answer, so a note can still be typed.
        if !sel.is_typing() && !widths.is_empty() && km.hit(&keymap::OVERLAY_PATTERN, &k) {
            let sel = self.pattern_picker();
            self.step = Some(Step::Pattern(sel));
            return Some(self);
        }
        if k.mods == Mods::NONE
            && let KeyCode::Char(c) = k.code
            && !sel.is_typing()
        {
            let rows = self.req.models.len() + widths.len() + 2;
            let row = match c {
                'y' => Some(0),
                'n' => Some(rows - 1),
                '1'..='9' => c.to_digit(10).map(|d| d as usize - 1).filter(|i| *i < rows),
                _ => None,
            };
            if let Some(i) = row {
                sel.select_row(i);
                self.step = Some(Step::Width(sel));
                return Some(self);
            }
        }
        match sel.on_key(k, km) {
            SelectResult::Pending => {
                self.step = Some(Step::Width(sel));
                Some(self)
            }
            SelectResult::Chosen(i) => self.width_chosen(widths, i.first().copied(), None, km),
            SelectResult::Noted(i, note) => self.width_chosen(widths, i.first().copied(), Some(note), km),
            SelectResult::Cancelled => self.answer(ApprovalDecision::Deny { note: None }),
            _ => {
                self.step = Some(Step::Width(sel));
                Some(self)
            }
        }
    }

    /// What the width step answered: once, a width (then ask where), or no.
    fn width_chosen(
        mut self,
        widths: Vec<(String, Vec<String>)>,
        row: Option<usize>,
        note: Option<String>,
        km: &Keymap,
    ) -> Option<Self> {
        let models = self.req.models.len();
        match row {
            Some(0) => self.answer(ApprovalDecision::Allow {
                scope: ApprovalScope::Once,
                note,
                patterns: None,
                model: None,
                secret: None,
            }),
            Some(i) if i <= models => {
                let model = Some(self.req.models[i - 1].selector.clone());
                self.answer(ApprovalDecision::Allow {
                    scope: ApprovalScope::Once,
                    note,
                    patterns: None,
                    model,
                    secret: None,
                })
            }
            Some(i) if i == models + widths.len() + 1 => self.answer(ApprovalDecision::Deny { note }),
            Some(i) => {
                let patterns = widths[i - 1 - models].1.clone();
                self.note = note;
                let sel = self.scope_picker(&patterns, km);
                self.step = Some(Step::Scope { patterns, sel });
                Some(self)
            }
            None => Some(self),
        }
    }

    fn pattern_key(mut self, k: Key, sel: Select, km: &Keymap) -> Option<Self> {
        let mut sel = sel;
        match sel.on_key(k, km) {
            SelectResult::Text(text) => {
                let patterns: Vec<String> =
                    text.split(',').map(str::trim).filter(|p| !p.is_empty()).map(String::from).collect();
                if patterns.is_empty() {
                    self.step = Some(Step::Pattern(sel));
                    return Some(self);
                }
                let picker = self.scope_picker(&patterns, km);
                self.step = Some(Step::Scope { patterns, sel: picker });
                Some(self)
            }
            SelectResult::Cancelled | SelectResult::Back => {
                let sel = Self::width_picker(&self.req);
                self.step = Some(Step::Width(sel));
                Some(self)
            }
            _ => {
                self.step = Some(Step::Pattern(sel));
                Some(self)
            }
        }
    }

    fn scope_key(mut self, k: Key, patterns: Vec<String>, mut sel: Select, km: &Keymap) -> Option<Self> {
        if k.mods == Mods::NONE
            && let KeyCode::Char(c) = k.code
            && !sel.is_typing()
        {
            let row = match c {
                'y' => Some(0),
                'n' => Some(3),
                '1'..='3' => c.to_digit(10).map(|d| d as usize - 1),
                _ => None,
            };
            if let Some(i) = row {
                sel.select_row(i);
                self.step = Some(Step::Scope { patterns, sel });
                return Some(self);
            }
        }
        match sel.on_key(k, km) {
            SelectResult::Pending => {
                self.step = Some(Step::Scope { patterns, sel });
                Some(self)
            }
            SelectResult::Chosen(i) => self.scope_chosen(patterns, i.first().copied(), None),
            SelectResult::Noted(i, note) => self.scope_chosen(patterns, i.first().copied(), Some(note)),
            SelectResult::Cancelled | SelectResult::Back => {
                let sel = Self::width_picker(&self.req);
                self.step = Some(Step::Width(sel));
                Some(self)
            }
            _ => {
                self.step = Some(Step::Scope { patterns, sel });
                Some(self)
            }
        }
    }

    fn scope_chosen(self, patterns: Vec<String>, row: Option<usize>, note: Option<String>) -> Option<Self> {
        let scope = match row {
            Some(0) => ApprovalScope::Session,
            Some(1) => ApprovalScope::Project,
            Some(2) => ApprovalScope::Global,
            _ => return self.answer(ApprovalDecision::Deny { note }),
        };
        self.answer(ApprovalDecision::Allow { scope, note, patterns: Some(patterns), model: None, secret: None })
    }

    fn secret_key(mut self, k: Key, mut sel: Select, km: &Keymap) -> Option<Self> {
        match sel.on_key(k, km) {
            SelectResult::Text(text) => {
                if text.is_empty() {
                    self.step = Some(Step::Secret(sel));
                    return Some(self);
                }
                self.answer(ApprovalDecision::Allow {
                    scope: ApprovalScope::Once,
                    note: None,
                    patterns: None,
                    model: None,
                    secret: Some(mu_common::secret::Secret::new(text)),
                })
            }
            SelectResult::Cancelled | SelectResult::Back => self.answer(ApprovalDecision::Deny { note: None }),
            _ => {
                self.step = Some(Step::Secret(sel));
                Some(self)
            }
        }
    }

    /// The turn it belonged to ended before it was answered.
    pub fn reply_closed(&self) -> bool {
        self.reply.as_ref().is_some_and(|r| r.is_closed())
    }

    /// The request and its unanswered reply, so the dialog can be reopened later.
    pub fn into_pending(mut self) -> Option<(ApprovalRequest, oneshot::Sender<ApprovalDecision>)> {
        self.reply.take().map(|r| (self.req, r))
    }
}

/// Show control bytes and bidi formatting as visible escapes, not as UI instructions.
/// Keep literal backslashes distinguishable from those escapes.
pub fn approval_literal(text: &str, multiline: bool) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\n' if multiline => out.push(c),
            '\n' | '\r' | '\t' | '\\' => out.extend(c.escape_debug()),
            '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{206f}' => {
                out.extend(c.escape_unicode());
            }
            c if c.is_control() => out.extend(c.escape_unicode()),
            _ => out.push(c),
        }
    }
    out
}

/// The body as at most 40 lines.
fn truncated(body: &str) -> String {
    const MAX: usize = 40;
    let lines: Vec<&str> = body.lines().collect();
    if lines.len() <= MAX {
        body.to_string()
    } else {
        format!("{}\n… ({} more lines)", lines[..MAX].join("\n"), lines.len() - MAX)
    }
}
#[cfg(test)]
mod tests {
    use super::approval_literal;

    #[test]
    fn approval_details_do_not_interpret_terminal_controls_or_drop_whitespace() {
        let cmd = "  printf '%s\\n'\tfoo\r\n\x1b[2J\u{202e}\n";
        assert_eq!(approval_literal(cmd, true), "  printf '%s\\\\n'\\tfoo\\r\n\\u{1b}[2J\\u{202e}\n");
        assert_eq!(approval_literal("/tmp/dir\nname", false), "/tmp/dir\\nname");
    }
}
