//! Tool results the window lets go of before it lets go of a turn. A closed result whose body is stored (its session
//! entry is the token) goes back to its stub when the window is full, oldest first, and a reader who opens it has the
//! body fetched again (`AgentView::want_body`, `install_body`).

use super::AgentView;
use crate::block::{Block, BlockId, ImageRef, ToolKind};
use mu_base::tool::ToolOutput;
use mu_base::wire::{deferred_tool, tool_stub};
use serde_json::Value;

/// Where the body of a tool result is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body {
    /// The view holds it.
    Held,
    /// Only the stub is held; the body is stored and nobody asked for it.
    Stub,
    /// It was asked for and the answer is out.
    Loading,
    /// The ask failed, and why.
    Failed(String),
}

impl Body {
    /// Whether the view lacks the body.
    pub fn missing(&self) -> bool {
        *self != Body::Held
    }
}

/// A body to ask the host for: `history_page { session, upto: token, tool: call }`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetch {
    pub block: BlockId,
    pub call: String,
    pub token: String,
}

/// Original result data for clients whose tool cards show output beyond the shared layout's facts.
pub struct ToolDetails<'a> {
    pub call: &'a str,
    pub name: &'a str,
    pub args: &'a Value,
    pub builtin: bool,
    pub output: &'a ToolOutput,
    pub fallback: Option<&'a str>,
    pub deferred: Option<&'a str>,
    pub loaded_token: Option<&'a str>,
}

struct Original {
    output: ToolOutput,
    fallback: Option<String>,
    bytes: usize,
    loaded: bool,
}

impl Original {
    fn new(output: &ToolOutput, fallback: Option<String>, loaded: bool) -> Self {
        let output = copy_output(output);
        let bytes = serde_json::to_string(&output).map_or(0, |s| s.len()) + fallback.as_ref().map_or(0, String::len);
        Self { output, fallback, bytes, loaded }
    }
}

pub(super) fn copy_output(output: &ToolOutput) -> ToolOutput {
    ToolOutput {
        text: output.text.clone(),
        display: output.display.clone(),
        is_error: output.is_error,
        details: output.details.clone(),
        meta: output.meta.clone(),
        images: output.images.iter().map(|_| Default::default()).collect(),
        changes: Vec::new(),
    }
}

/// What a closed result was, to build it again with or without its body.
pub(super) struct Source {
    call: String,
    name: String,
    args: Value,
    /// What the copy of `args` weighs (`AgentView::held_bytes`).
    args_bytes: usize,
    /// Stubbing it would not make the entry lighter.
    keeps: bool,
    builtin: bool,
    /// The facts without the body (`tool_stub`).
    stub: ToolOutput,
    /// Where the body is stored; a live result learns it from `ToolStored`.
    token: Option<String>,
    body: Body,
    original: Option<Original>,
}

/// A body the GUI can show when the tool's blocks carry it: reads, searches and the like show their facts only.
fn holds_body(kind: &ToolKind, stub: &ToolOutput) -> bool {
    stub.is_error
        || !matches!(
            kind,
            ToolKind::Read { .. }
                | ToolKind::Grep { .. }
                | ToolKind::Glob { .. }
                | ToolKind::Todo { .. }
                | ToolKind::Ask { .. }
                | ToolKind::Chart(_)
                | ToolKind::Present
        )
}

fn blocks_of(source: &Source, output: &ToolOutput) -> (ToolKind, Vec<crate::block::ToolBlock>) {
    let (name, args) = (&source.name, &source.args);
    let kind = ToolKind::from_call(name, source.builtin, args).from_result(args, output);
    let blocks = kind.blocks(name, args, output);
    (kind, blocks)
}

pub(super) struct ResultNote<'a> {
    pub id: BlockId,
    pub call: &'a str,
    pub name: &'a str,
    pub args: &'a Value,
    pub builtin: bool,
    pub output: &'a ToolOutput,
    pub fallback: Option<String>,
}

impl AgentView {
    /// Notes the closed result `id` of call `call` when its body can be let go of: a stub that names where its body is
    /// stored, or a result `tool_stub` would reduce to one.
    pub(super) fn note_result(&mut self, note: ResultNote<'_>) {
        let ResultNote { id, call, name, args, builtin, output, fallback } = note;
        if self.retention == super::Retention::Open {
            return;
        }
        self.last_results.insert(call.to_string(), id);
        self.awaiting_stored = None;
        let original = self.block_window.is_some();
        let (stub, token, body) = match deferred_tool(output) {
            Some(token) if !token.is_empty() => {
                let stub = ToolOutput {
                    text: output.text.clone(),
                    is_error: output.is_error,
                    display: output.display.clone(),
                    details: None,
                    meta: output.meta.clone(),
                    images: Vec::new(),
                    changes: Vec::new(),
                };
                (stub, Some(token.to_string()), Body::Stub)
            }
            _ => match tool_stub(name, output) {
                Some(stub) => (stub, None, Body::Held),
                None if original => (ToolOutput::ok(""), None, Body::Held),
                None => return,
            },
        };
        let kind = ToolKind::from_call(name, builtin, args).from_result(args, &stub);
        if !original && !holds_body(&kind, &stub) {
            return;
        }
        let waits = token.is_none() && self.stored_notices && !self.catching_up && tool_stub(name, output).is_some();
        let source = Source {
            call: call.into(),
            name: name.into(),
            args: args.clone(),
            args_bytes: args.to_string().len(),
            keeps: false,
            builtin,
            stub,
            token,
            body,
            original: original.then(|| Original::new(output, fallback, false)),
        };
        self.tools.insert(id, source);
        if waits {
            self.awaiting_stored = Some(id);
        }
    }

    pub(super) fn result_bytes(&self, id: BlockId) -> usize {
        self.tools.get(&id).map_or(0, |s| s.args_bytes + s.original.as_ref().map_or(0, |o| o.bytes))
    }

    /// The newest result of call `call` is stored as session entry `entry`. A call id may repeat: an earlier result of
    /// it is not the one the notice is about, and one that cannot be let go of has nothing to learn.
    pub(super) fn tool_stored(&mut self, call: &str, entry: String) {
        let Some(&id) = self.last_results.get(call) else { return };
        if self.awaiting_stored == Some(id) {
            self.awaiting_stored = None;
        }
        if entry.is_empty() {
            return;
        }
        if let Some(source) = self.tools.get_mut(&id).filter(|s| s.token.is_none()) {
            source.token = Some(entry);
        }
    }

    /// The asks that were out belong to a connection that is gone: their answers are discarded, so those results
    /// are asked for again.
    pub(super) fn forget_loading(&mut self) {
        let loading: Vec<BlockId> =
            self.tools.iter().filter(|(_, s)| s.body == Body::Loading).map(|(id, _)| *id).collect();
        for id in loading {
            if let Some(source) = self.tools.get_mut(&id) {
                source.body = Body::Stub;
            }
            self.touch_block(id);
        }
    }

    /// Where the body of the result `id` is, for a result whose body the view can let go of and ask for again.
    pub fn body(&self, id: BlockId) -> Option<&Body> {
        self.tools.get(&id).map(|s| &s.body)
    }

    pub fn tool_details(&self, id: BlockId) -> Option<ToolDetails<'_>> {
        let source = self.tools.get(&id)?;
        let original = source.original.as_ref()?;
        Some(ToolDetails {
            call: &source.call,
            name: &source.name,
            args: &source.args,
            builtin: source.builtin,
            output: &original.output,
            fallback: original.fallback.as_deref(),
            deferred: source.body.missing().then_some(source.token.as_deref()).flatten(),
            loaded_token: original.loaded.then_some(source.token.as_deref()).flatten(),
        })
    }

    /// Finds the retained result awaiting this body, even when a call ID repeated in another turn.
    pub fn deferred_result(&self, call: &str, token: &str) -> Option<BlockId> {
        self.tools.iter().rev().find_map(|(&id, source)| {
            (source.call == call && source.token.as_deref() == Some(token) && source.body.missing()).then_some(id)
        })
    }

    /// How many bodies are being asked for.
    pub fn loading_bodies(&self) -> usize {
        self.tools.values().filter(|s| s.body == Body::Loading).count()
    }

    /// Whether the output of the result `id` is not held: it is stored, and a reader who needs it has it read first.
    pub fn needs_body(&self, id: BlockId) -> bool {
        self.tools.get(&id).is_some_and(|s| s.token.is_some() && s.body.missing())
    }

    /// Tells the view which results a reader has open: their bodies are kept while they are. A failed fetch of a
    /// result that is no longer open is forgotten, so that opening it again asks again.
    pub fn set_pinned(&mut self, ids: impl IntoIterator<Item = BlockId>) {
        let pinned: std::collections::HashSet<BlockId> = ids.into_iter().collect();
        let left: Vec<BlockId> = self.pinned.difference(&pinned).copied().collect();
        self.pinned = pinned;
        for id in left {
            if let Some(source) = self.tools.get_mut(&id).filter(|s| matches!(s.body, Body::Failed(_))) {
                source.body = Body::Stub;
                self.touch_block(id);
            }
        }
    }

    /// The reader opened the result `id`: what to ask the host for when only its stub is held and its body is stored
    /// (and now `Loading`), else `None`.
    pub fn want_body(&mut self, id: BlockId) -> Option<Fetch> {
        let source = self.tools.get_mut(&id).filter(|s| s.body == Body::Stub)?;
        let token = source.token.clone()?;
        source.body = Body::Loading;
        let call = source.call.clone();
        self.touch_block(id);
        Some(Fetch { block: id, call, token })
    }

    /// The body asked for with `token` has come. A stale answer (the result is gone, or was fetched for another token,
    /// or is held already) changes nothing and gives `false`.
    pub fn install_body(&mut self, id: BlockId, token: &str, output: &ToolOutput) -> bool {
        let Some(source) = self.tools.get(&id).filter(|s| s.token.as_deref() == Some(token) && s.body.missing()) else {
            return false;
        };
        let Some(i) = self.index_of(id) else { return false };
        let (kind, blocks) = blocks_of(source, output);
        let held = match &self.entries[i].block {
            Block::Result { images, .. } => !images.is_empty(),
            _ => return false,
        };
        let fresh: Vec<ImageRef> = output.images.iter().map(|img| ImageRef::of(&self.blobs, img)).collect();
        if let Block::Result { kind: k, blocks: b, images } = &mut self.entries[i].block {
            *k = kind;
            *b = blocks;
            if !held {
                *images = fresh;
            }
        }
        if let Some(source) = self.tools.get_mut(&id) {
            source.body = Body::Held;
            if source.original.is_some() {
                source.original = Some(Original::new(output, None, true));
            }
        }
        self.touch_block(id);
        true
    }

    /// The body asked for with `token` could not be had: shown while the result is open, and forgotten (so that
    /// opening it again asks again) when it is not. A stale answer changes nothing.
    pub fn body_failed(&mut self, id: BlockId, token: &str, reason: String) {
        let open = self.pinned.contains(&id);
        let Some(source) = self.tools.get_mut(&id).filter(|s| s.token.as_deref() == Some(token) && s.body.missing())
        else {
            return;
        };
        source.body = if open { Body::Failed(reason) } else { Body::Stub };
        self.touch_block(id);
    }

    fn touch_block(&mut self, id: BlockId) {
        if let Some(i) = self.index_of(id) {
            self.touch(i);
        }
    }

    /// Takes the bodies of the oldest results that have a token back to their stubs until the closed entries hold at
    /// most `cap` bytes. A result a reader has open keeps its body.
    pub(super) fn stub_to(&mut self, cap: usize) {
        let cap = self.limit(cap);
        let mut held = self.held_bytes();
        if held <= cap {
            return;
        }
        let candidates: Vec<BlockId> = self
            .tools
            .iter()
            .filter(|(id, s)| s.body == Body::Held && s.token.is_some() && !s.keeps && !self.pinned.contains(id))
            .map(|(id, _)| *id)
            .collect();
        for id in candidates {
            if held <= cap {
                break;
            }
            held = held.saturating_sub(self.stub_entry(id));
        }
    }

    /// The result `id` goes back to its stub when that makes it lighter (a `write`'s stub still names the whole file):
    /// how many bytes that freed.
    fn stub_entry(&mut self, id: BlockId) -> usize {
        let (Some(i), Some(source)) = (self.index_of(id), self.tools.get(&id)) else { return 0 };
        // A background launch's row becomes its job's card (`AgentEvent::Jobs`).
        let Block::Result { images, .. } = &self.entries[i].block else {
            if let Some(source) = self.tools.get_mut(&id) {
                source.keeps = true;
            }
            return 0;
        };
        let (kind, blocks) = blocks_of(source, &source.stub);
        let mut lighter = Block::Result { kind, blocks, images: Vec::new() };
        let before = self.entries[i].block.weight();
        let after = lighter.weight() + images.iter().map(ImageRef::weight).sum::<usize>();
        if after >= before && source.original.is_none() {
            if let Some(source) = self.tools.get_mut(&id) {
                source.keeps = true;
            }
            return 0;
        }
        let e = &mut self.entries[i];
        if let (Block::Result { images: held, .. }, Block::Result { images, .. }) = (&mut e.block, &mut lighter) {
            std::mem::swap(held, images);
        }
        e.block = lighter;
        self.touch(i);
        let mut freed = before.saturating_sub(after);
        if let Some(source) = self.tools.get_mut(&id) {
            source.body = Body::Stub;
            if let Some(original) = &mut source.original {
                let stub = Original::new(&source.stub, None, false);
                freed = freed.saturating_add(original.bytes.saturating_sub(stub.bytes));
                *original = stub;
            }
        }
        freed
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Change, Retention};
    use super::*;
    use crate::limits::BROWSING_FACTOR;
    use mu_base::events::AgentEvent;
    use serde_json::json;

    fn window(cap: usize) -> AgentView {
        let mut v = AgentView::new(true, false).with_retention(Retention::Window { cap });
        v.on_event(AgentEvent::ConnectionWire(mu_base::wire::WIRE));
        v
    }

    /// A turn: a prompt, `calls` results of `size` bytes (`<turn>-<n>`, each stored as session entry `e<turn>-<n>`
    /// unless `stored` is off) and a short reply.
    fn turn(v: &mut AgentView, n: usize, calls: usize, size: usize, stored: bool) {
        v.on_event(AgentEvent::TurnMark { leaf: Some(format!("leaf{n}")) });
        v.on_event(AgentEvent::TurnStart);
        v.on_event(AgentEvent::UserPrompt { text: format!("q{n}"), images: Vec::new(), command: None });
        for c in 0..calls {
            let id = format!("{n}-{c}");
            v.on_event(AgentEvent::ToolStart {
                id: id.clone(),
                name: "fetch".into(),
                args: json!({"url": "u"}),
                builtin: true,
            });
            v.on_event(AgentEvent::ToolEnd {
                id: id.clone(),
                name: "fetch".into(),
                output: ToolOutput::ok(format!("{id} {}", "x".repeat(size))),
            });
            if stored {
                v.on_event(AgentEvent::ToolStored { id: id.clone(), entry: format!("e{id}") });
            }
        }
        v.on_event(AgentEvent::Text("done".into()));
        v.on_event(AgentEvent::BlockEnd);
        v.on_event(AgentEvent::TurnEnd { aborted: false });
    }

    fn results(v: &AgentView) -> Vec<BlockId> {
        v.entries().iter().filter(|e| matches!(e.block, Block::Result { .. })).map(|e| e.id).collect()
    }

    fn text_of(v: &AgentView, id: BlockId) -> String {
        match &v.entry(id).expect("the entry").block {
            Block::Result { blocks, .. } => blocks
                .iter()
                .filter_map(|b| match b {
                    crate::block::ToolBlock::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect(),
            other => panic!("not a result: {other:?}"),
        }
    }

    fn evicted(changes: &[Change]) -> bool {
        changes.iter().any(|c| matches!(c, Change::Evicted(_)))
    }

    #[test]
    fn a_full_window_stubs_the_oldest_stored_results_before_it_lets_a_turn_go() {
        let mut v = window(20_000);
        turn(&mut v, 1, 3, 4000, true);
        turn(&mut v, 2, 3, 4000, true);
        assert!(v.held_bytes() > 20_000);
        let changes = v.take_changes();
        assert!(!evicted(&changes), "{changes:?}");
        assert!(v.entries().iter().any(|e| matches!(&e.block, Block::UserPrompt { text, .. } if text == "q1")));
        assert!(v.held_bytes() <= 20_000, "{}", v.held_bytes());
        let ids = results(&v);
        let stubbed: Vec<bool> = ids.iter().map(|id| v.body(*id) == Some(&Body::Stub)).collect();
        assert_eq!(stubbed, [true, true, true, false, false, false], "oldest first");
        assert!(text_of(&v, ids[0]).is_empty() && text_of(&v, ids[5]).starts_with("2-2 "));
    }

    #[test]
    fn a_turn_goes_only_when_stubbing_every_stored_body_is_not_enough() {
        let mut v = window(3_000);
        turn(&mut v, 1, 2, 4000, true);
        turn(&mut v, 2, 2, 4000, true);
        let changes = v.take_changes();
        assert!(evicted(&changes), "{changes:?}");
        assert!(v.held_bytes() <= 3_000, "{}", v.held_bytes());
        assert!(results(&v).iter().all(|id| v.body(*id) == Some(&Body::Stub)), "what stays is stubbed too");
        assert_eq!(v.earlier(), Some("leaf2"));
    }

    #[test]
    fn a_result_with_no_stored_entry_keeps_its_body_and_the_window_lets_a_turn_go_instead() {
        let mut v = window(10_000);
        turn(&mut v, 1, 2, 4000, false);
        turn(&mut v, 2, 2, 4000, false);
        let changes = v.take_changes();
        assert!(evicted(&changes), "{changes:?}");
        assert!(results(&v).iter().all(|id| v.body(*id) == Some(&Body::Held)));
        assert!(results(&v).iter().all(|id| text_of(&v, *id).len() > 4000));
    }

    #[test]
    fn results_that_are_conversation_or_have_no_body_are_never_stubbed() {
        let mut v = window(1_000);
        v.on_event(AgentEvent::TurnMark { leaf: None });
        let big = "y".repeat(4000);
        for (id, name) in [("a", "ask"), ("c", "chart"), ("r", "read")] {
            v.on_event(AgentEvent::ToolStart { id: id.into(), name: name.into(), args: json!({}), builtin: true });
            v.on_event(AgentEvent::ToolEnd { id: id.into(), name: name.into(), output: ToolOutput::ok(big.clone()) });
            v.on_event(AgentEvent::ToolStored { id: id.into(), entry: format!("e{id}") });
        }
        v.take_changes();
        for e in v.entries() {
            assert_eq!(v.body(e.id), None, "{:?}", e.block);
        }
    }

    #[test]
    fn a_result_the_reader_has_open_keeps_its_body_while_it_is_open() {
        let mut v = window(10_000);
        turn(&mut v, 1, 3, 4000, true);
        turn(&mut v, 2, 1, 100, true);
        let ids = results(&v);
        v.set_pinned([ids[0]]);
        let changes = v.take_changes();
        assert!(!evicted(&changes), "{changes:?}");
        assert_eq!(v.body(ids[0]), Some(&Body::Held));
        assert_eq!(v.body(ids[1]), Some(&Body::Stub));
        assert!(text_of(&v, ids[0]).len() > 4000);
        v.set_pinned([]);
        v.take_changes();
        assert!(v.held_bytes() <= 10_000);
    }

    #[test]
    fn a_fetched_body_is_installed_only_for_the_token_it_was_asked_with() {
        let mut v = window(5_000);
        turn(&mut v, 1, 2, 4000, true);
        turn(&mut v, 2, 1, 100, true);
        v.take_changes();
        let id = results(&v)[0];
        assert_eq!(v.body(id), Some(&Body::Stub));
        let fetch = v.want_body(id).expect("a stub with a token is asked for");
        assert_eq!((fetch.call.as_str(), fetch.token.as_str()), ("1-0", "e1-0"));
        assert_eq!(v.body(id), Some(&Body::Loading));
        assert_eq!(v.want_body(id), None, "asked once");

        let body = ToolOutput::ok("the real output");
        assert!(!v.install_body(id, "other", &body), "another token");
        assert!(!v.install_body(BlockId(1), "e1-0", &body), "no such entry");
        assert_eq!(v.body(id), Some(&Body::Loading));
        assert!(v.install_body(id, "e1-0", &body));
        assert_eq!(text_of(&v, id), "the real output");
        assert_eq!(v.body(id), Some(&Body::Held));
        assert!(!v.install_body(id, "e1-0", &ToolOutput::ok("again")), "held already");
        assert_eq!(text_of(&v, id), "the real output");
    }

    #[test]
    fn a_failed_fetch_is_shown_and_asked_again_once_the_row_was_closed() {
        let mut v = window(5_000);
        turn(&mut v, 1, 2, 4000, true);
        turn(&mut v, 2, 1, 100, true);
        v.take_changes();
        let id = results(&v)[0];
        v.set_pinned([id]);
        v.want_body(id).expect("asked");
        v.body_failed(id, "other", "stale".into());
        assert_eq!(v.body(id), Some(&Body::Loading));
        v.body_failed(id, "e1-0", "gone".into());
        assert_eq!(v.body(id), Some(&Body::Failed("gone".into())));
        assert_eq!(v.want_body(id), None, "no ask loop while it stays open");
        v.set_pinned([]);
        assert_eq!(v.body(id), Some(&Body::Stub));
        assert!(v.want_body(id).is_some());
    }

    #[test]
    fn a_stub_that_arrives_from_the_host_names_its_token() {
        let mut v = window(1 << 20);
        v.on_event(AgentEvent::TurnMark { leaf: None });
        v.on_event(AgentEvent::ToolStart { id: "t".into(), name: "fetch".into(), args: json!({}), builtin: true });
        let mut stub = ToolOutput::ok("");
        stub.details = Some(json!({"muDeferred": "entry-9"}));
        v.on_event(AgentEvent::ToolEnd { id: "t".into(), name: "fetch".into(), output: stub });
        let id = results(&v)[0];
        assert_eq!(v.body(id), Some(&Body::Stub));
        let fetch = v.want_body(id).expect("asked");
        assert_eq!((fetch.call.as_str(), fetch.token.as_str()), ("t", "entry-9"));
        assert!(v.install_body(id, "entry-9", &ToolOutput::ok("full")));
        assert_eq!(text_of(&v, id), "full");
    }

    #[test]
    fn an_older_page_brings_its_stubs_with_it() {
        let mut v = window(1 << 20);
        v.on_event(AgentEvent::TurnMark { leaf: None });
        let mut stub = ToolOutput::ok("");
        stub.details = Some(json!({"muDeferred": "entry-1"}));
        v.prepend(
            vec![
                AgentEvent::ToolStart { id: "p".into(), name: "fetch".into(), args: json!({}), builtin: true },
                AgentEvent::ToolEnd { id: "p".into(), name: "fetch".into(), output: stub },
            ],
            None,
        );
        let id = results(&v)[0];
        assert_eq!(v.body(id), Some(&Body::Stub));
        assert_eq!(v.want_body(id).map(|f| f.token), Some("entry-1".to_string()));
    }

    /// A turn `n` whose only call runs `name` with `args` and ends with `output`; its result is not stored.
    fn call_turn(v: &mut AgentView, n: usize, name: &str, args: Value, output: ToolOutput) {
        let id = format!("{n}-0");
        v.on_event(AgentEvent::TurnMark { leaf: Some(format!("leaf{n}")) });
        v.on_event(AgentEvent::TurnStart);
        v.on_event(AgentEvent::UserPrompt { text: format!("q{n}"), images: Vec::new(), command: None });
        v.on_event(AgentEvent::ToolStart { id: id.clone(), name: name.into(), args, builtin: true });
        v.on_event(AgentEvent::ToolEnd { id, name: name.into(), output });
    }

    fn finish(v: &mut AgentView) {
        v.on_event(AgentEvent::Text("done".into()));
        v.on_event(AgentEvent::BlockEnd);
        v.on_event(AgentEvent::TurnEnd { aborted: false });
    }

    #[test]
    fn a_turn_that_holds_a_result_the_reader_opened_is_not_let_go_of() {
        let mut v = window(5_000);
        turn(&mut v, 1, 1, 4000, true);
        turn(&mut v, 2, 1, 4000, true);
        v.take_changes();
        let open = results(&v)[0];
        assert_eq!(v.body(open), Some(&Body::Stub));
        v.set_pinned([open]);
        v.want_body(open).expect("asked");
        // Results with no stored entry cannot be stubbed: only a turn can go.
        turn(&mut v, 3, 1, 4000, false);
        turn(&mut v, 4, 1, 4000, false);
        let changes = v.take_changes();
        assert!(!evicted(&changes), "{changes:?}");
        assert!(v.held_bytes() <= 5_000 * BROWSING_FACTOR, "{}", v.held_bytes());
        assert!(v.entry(open).is_some(), "the row being opened is still there");
        assert!(v.install_body(open, "e1-0", &ToolOutput::ok("the real output")));
        assert_eq!(text_of(&v, open), "the real output");
        v.set_pinned([]);
        let changes = v.take_changes();
        assert!(evicted(&changes), "a closed row lets its turn go: {changes:?}");
    }

    #[test]
    fn a_turn_holding_an_open_result_goes_once_the_window_is_past_browsing_size() {
        let mut v = window(5_000);
        turn(&mut v, 1, 1, 4000, true);
        turn(&mut v, 2, 1, 4000, true);
        v.take_changes();
        let open = results(&v)[0];
        v.set_pinned([open]);
        v.want_body(open).expect("asked");
        turn(&mut v, 3, 2, 4000, false);
        turn(&mut v, 4, 2, 4000, false);
        turn(&mut v, 5, 2, 4000, false);
        let changes = v.take_changes();
        assert!(evicted(&changes), "{changes:?}");
        assert!(v.entry(open).is_none(), "the open row went with its turn");
        assert!(!v.install_body(open, "e1-0", &ToolOutput::ok("late")), "its answer is stale");
    }

    #[test]
    fn prose_turns_keep_arriving_while_a_first_turn_result_is_open_and_the_window_stays_bounded() {
        let cap = 3_000;
        let mut v = window(cap);
        turn(&mut v, 1, 1, 1000, true);
        v.take_changes();
        let open = results(&v)[0];
        v.set_pinned([open]);
        let prose = |v: &mut AgentView, n: usize| {
            v.on_event(AgentEvent::TurnMark { leaf: Some(format!("leaf{n}")) });
            v.on_event(AgentEvent::TurnStart);
            v.on_event(AgentEvent::UserPrompt { text: format!("q{n}"), images: Vec::new(), command: None });
            v.on_event(AgentEvent::Text("t".repeat(500)));
            v.on_event(AgentEvent::BlockEnd);
            v.on_event(AgentEvent::TurnEnd { aborted: false });
        };
        let before = v.held_bytes();
        prose(&mut v, 2);
        let one_turn = v.held_bytes() - before;
        let mut gone = false;
        for n in 3..80 {
            prose(&mut v, n);
            gone |= evicted(&v.take_changes());
            assert!(v.held_bytes() <= cap * BROWSING_FACTOR + one_turn, "turn {n}: {}", v.held_bytes());
        }
        assert!(gone && v.entry(open).is_none(), "the open result's turn went in the end");
    }

    #[test]
    fn a_retained_reconnect_asks_again_for_a_body_whose_answer_it_discards() {
        let mut v = window(5_000);
        turn(&mut v, 1, 2, 4000, true);
        turn(&mut v, 2, 1, 100, true);
        v.take_changes();
        let id = results(&v)[0];
        v.set_pinned([id]);
        v.want_body(id).expect("asked");
        assert_eq!(v.body(id), Some(&Body::Loading));
        v.on_event(AgentEvent::HistoryCheckpoint);
        v.on_event(AgentEvent::ReplayRetained);
        assert_eq!(v.body(id), Some(&Body::Stub), "the answer of the old connection is not coming");
        assert!(v.want_body(id).is_some(), "the next sync asks again");
    }

    #[test]
    fn a_result_waits_for_its_notice_only_when_it_arrives_live_on_a_connection_that_sends_one() {
        let big = || format!("2-0 {}", "x".repeat(4000));
        let after_replay = |v: &mut AgentView| {
            turn(v, 1, 1, 4000, false);
            v.take_changes();
            call_turn(v, 2, "fetch", json!({}), ToolOutput::ok(big()));
            v.take_changes()
        };
        // Replayed history has its notices in the stored part, or none at all (an older agent).
        let mut v = window(5_000);
        v.on_event(AgentEvent::Replay(true));
        assert!(evicted(&after_replay(&mut v)), "a replayed result waits for nothing");
        // A reconnect may negotiate a wire that does not carry the notice.
        let mut v = window(5_000);
        v.on_event(AgentEvent::Replay(true));
        v.on_event(AgentEvent::ConnectionWire(mu_base::wire::STORED_TOOLS_WIRE - 1));
        v.on_event(AgentEvent::Replay(false));
        assert!(evicted(&after_replay(&mut v)), "nobody sends the notice");
        // The end of the catch-up ends the wait.
        let mut v = window(5_000);
        turn(&mut v, 1, 1, 4000, false);
        v.take_changes();
        call_turn(&mut v, 2, "fetch", json!({}), ToolOutput::ok(big()));
        assert!(!evicted(&v.take_changes()), "a live result waits");
        v.on_event(AgentEvent::Replay(false));
        assert!(evicted(&v.take_changes()));
        // A notice with no entry names nothing to fetch.
        let mut v = window(5_000);
        turn(&mut v, 1, 1, 4000, false);
        v.take_changes();
        call_turn(&mut v, 2, "fetch", json!({}), ToolOutput::ok(big()));
        v.on_event(AgentEvent::ToolStored { id: "2-0".into(), entry: String::new() });
        assert!(evicted(&v.take_changes()), "the wait is over");
        let last = *results(&v).last().unwrap();
        assert_eq!(v.body(last), Some(&Body::Held));
        assert!(!v.needs_body(last), "nothing to read it from");
    }

    #[test]
    fn a_notice_names_the_newest_result_of_its_call_and_no_other() {
        let mut v = window(1 << 20);
        v.on_event(AgentEvent::TurnMark { leaf: None });
        let run = |v: &mut AgentView, name: &str, text: &str| {
            v.on_event(AgentEvent::ToolStart { id: "c".into(), name: name.into(), args: json!({}), builtin: true });
            v.on_event(AgentEvent::ToolEnd { id: "c".into(), name: name.into(), output: ToolOutput::ok(text) });
        };
        run(&mut v, "fetch", "the first");
        // The same call id again, for a result that is not let go of (a read shows only its facts).
        run(&mut v, "read", "p\nthe second");
        v.on_event(AgentEvent::ToolStored { id: "c".into(), entry: "e2".into() });
        let first = results(&v)[0];
        assert_eq!(v.tools[&first].token, None, "the first result was not what was stored");
        run(&mut v, "fetch", "the third");
        v.on_event(AgentEvent::ToolStored { id: "c".into(), entry: "e3".into() });
        let third = results(&v)[2];
        assert_eq!(v.tools[&third].token.as_deref(), Some("e3"));
        assert_eq!(v.tools[&first].token, None);
    }

    #[test]
    fn a_result_waiting_for_its_notice_costs_no_turn_and_one_that_never_gets_it_costs_one_at_the_turn_end() {
        let mut v = window(5_000);
        turn(&mut v, 1, 1, 4000, true);
        v.take_changes();
        call_turn(&mut v, 2, "fetch", json!({}), ToolOutput::ok(format!("2-0 {}", "x".repeat(4000))));
        let changes = v.take_changes();
        assert!(!evicted(&changes), "the notice is still to come: {changes:?}");
        v.on_event(AgentEvent::ToolStored { id: "2-0".into(), entry: "e2-0".into() });
        let changes = v.take_changes();
        assert!(!evicted(&changes), "both results fit as stubs: {changes:?}");
        assert!(results(&v).iter().all(|id| v.body(*id) == Some(&Body::Stub)));
        assert_eq!(v.earlier(), None);

        // No notice: a newer result stops the wait for the older one, and the end of the turn for the newest.
        let mut v = window(5_000);
        turn(&mut v, 1, 1, 4000, true);
        v.take_changes();
        call_turn(&mut v, 2, "fetch", json!({}), ToolOutput::ok(format!("2-0 {}", "x".repeat(4000))));
        assert!(!evicted(&v.take_changes()));
        v.on_event(AgentEvent::ToolStart { id: "2-1".into(), name: "fetch".into(), args: json!({}), builtin: true });
        v.on_event(AgentEvent::ToolEnd {
            id: "2-1".into(),
            name: "fetch".into(),
            output: ToolOutput::ok(format!("2-1 {}", "x".repeat(4000))),
        });
        assert!(!evicted(&v.take_changes()), "the newest result still waits");
        finish(&mut v);
        let changes = v.take_changes();
        assert!(evicted(&changes), "its turn is over, so it will not be stored: {changes:?}");
    }

    #[test]
    fn a_write_the_stub_would_not_lighten_is_kept_and_another_result_is_stubbed_instead() {
        let mut v = window(6_000);
        let content = "line\n".repeat(200);
        let mut written = ToolOutput::ok("Wrote f.txt");
        written.display = Some(content.clone());
        call_turn(&mut v, 1, "write", json!({"path": "f.txt", "content": content}), written);
        v.on_event(AgentEvent::ToolStored { id: "1-0".into(), entry: "e1-0".into() });
        finish(&mut v);
        turn(&mut v, 2, 1, 6000, true);
        let held = v.held_bytes();
        let changes = v.take_changes();
        assert!(held > 6_000, "{held}");
        let ids = results(&v);
        assert_eq!(v.body(ids[0]), Some(&Body::Held), "stubbing the write would not free anything");
        assert_eq!(v.body(ids[1]), Some(&Body::Stub));
        assert!(!evicted(&changes), "{changes:?}");
        assert!(v.held_bytes() <= 6_000, "{}", v.held_bytes());
    }

    #[test]
    fn the_copy_of_a_calls_arguments_counts_as_held() {
        let content = "line\n".repeat(1000);
        let mut with = window(1 << 20);
        let mut written = ToolOutput::ok("Wrote f.txt");
        written.display = Some(content.clone());
        call_turn(&mut with, 1, "write", json!({"path": "f.txt", "content": content}), written);
        finish(&mut with);
        let shown: usize = with.entries().iter().map(|e| e.block.weight()).sum();
        assert!(with.held_bytes() >= shown + content.len(), "{} of {shown} shown", with.held_bytes());
    }

    #[test]
    fn a_fetch_that_failed_while_its_row_was_closed_is_asked_again_when_it_opens() {
        let mut v = window(5_000);
        turn(&mut v, 1, 2, 4000, true);
        turn(&mut v, 2, 1, 100, true);
        v.take_changes();
        let id = results(&v)[0];
        v.set_pinned([id]);
        v.want_body(id).expect("asked");
        v.set_pinned([]);
        v.body_failed(id, "e1-0", "gone".into());
        assert_eq!(v.body(id), Some(&Body::Stub), "nobody is looking at the failure");
        v.set_pinned([id]);
        assert!(v.want_body(id).is_some(), "the first reopening asks again");
    }

    #[test]
    fn a_view_that_keeps_only_what_is_open_notes_no_results() {
        let mut v = AgentView::new(true, false).with_retention(Retention::Open);
        turn(&mut v, 1, 2, 4000, true);
        v.take_changes();
        v.take_changes();
        assert!(v.tools.is_empty() && v.entries().is_empty());
    }
}
