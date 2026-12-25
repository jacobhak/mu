use mu_base::catchup::Catchup;
use mu_base::events::AgentEvent;
use mu_base::usage_line::UsageItems;
use mu_base::wire::{
    DEFERRED_TOOLS_WIRE, REQUEST_WIRE, SnapshotPage, TIMING_WIRE, USAGE_WIRE, compact_tools, conversation_size,
    events_size, without_image_data,
};
use mu_session::session::format;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

const PAGE_BYTES: usize = 24 * 1024;
const PAGE_BLOCKS: usize = 48;
const BLOCK_BYTES: usize = 1024 * 1024;
const WINDOW_BYTES: usize = 16 * 1024 * 1024;
const WINDOW_BLOCKS: usize = 20_000;
const PREVIEW_CHARS: usize = 300;
const OVERSIZED: &str = "An oversized transcript block is not shown";
const PAST_WINDOW: &str = "Some older transcript blocks are not shown";
/// Hard bounds of a page that is filled by conversation, where tool stubs weigh little.
const COMPACT_PAGE_BYTES: usize = 256 * 1024;
const COMPACT_PAGE_BLOCKS: usize = 512;

/// The immutable pages between the latest page and the cursor for the rest of the session file, and the tool
/// outputs their stubs stand for.
#[derive(Clone)]
pub(super) struct Pages(Rc<Held>);

struct Held {
    older: HashMap<String, Value>,
    tools: HashMap<String, Value>,
}

impl Pages {
    pub(super) fn attach(catchup: &Catchup, path: Option<&Path>, wire: u32, usage: UsageItems) -> (Self, Value) {
        let timings = wire >= TIMING_WIRE;
        // A page is read whole, so an older peer must not find an event it cannot name in it.
        let usage = if wire >= USAGE_WIRE { usage } else { UsageItems::default() };
        let compact = wire >= DEFERRED_TOOLS_WIRE;
        let size = if compact { conversation_size } else { events_size };
        let (mut history, earlier) = match (path, catchup.turn_base()) {
            (None, _) | (_, Some(None)) => (Vec::new(), None),
            (Some(path), base) => if timings {
                format::timed_history_page(path, base.flatten(), PAGE_BYTES, size, usage)
            } else {
                format::history_page(path, base.flatten(), PAGE_BYTES, size, usage)
            }
            .unwrap_or_default(),
        };
        history.iter_mut().for_each(without_image_data);
        let mut blocks = catchup.snapshot_blocks(history);
        blocks.retain_mut(|block| {
            block.retain(|e| match e {
                AgentEvent::Timing(_) => timings,
                AgentEvent::UsageLine { .. } => wire >= USAGE_WIRE,
                AgentEvent::Request(_) => wire >= REQUEST_WIRE,
                _ => true,
            });
            !block.is_empty()
        });
        let tools = if compact { defer_tools(&mut blocks) } else { HashMap::new() };
        Self::paginate(sized(blocks), earlier, compact, tools)
    }

    fn paginate(
        blocks: Vec<(Vec<AgentEvent>, usize)>,
        mut earlier: Option<String>,
        compact: bool,
        tools: HashMap<String, Value>,
    ) -> (Self, Value) {
        let (max_blocks, max_bytes) =
            if compact { (COMPACT_PAGE_BLOCKS, COMPACT_PAGE_BYTES) } else { (PAGE_BLOCKS, PAGE_BYTES) };
        let mut pages = Vec::new();
        let mut page = Vec::new();
        let (mut bytes, mut weight, mut held) = (0, 0, 0);
        let mut has_message = false;
        for (i, (mut block, mut size)) in blocks.into_iter().rev().enumerate() {
            let cut = i >= WINDOW_BLOCKS || held + size > WINDOW_BYTES;
            if cut {
                block = vec![AgentEvent::Notice(PAST_WINDOW.into())];
                size = block_bytes(&block);
            }
            held += size;
            let weighs = if compact { conversation_size(&block) } else { size };
            // A single large block takes a page by itself, so no page starts halfway through a block.
            if !page.is_empty()
                && (page.len() >= max_blocks || bytes + size > max_bytes || has_message && weight + weighs > PAGE_BYTES)
            {
                pages.push(std::mem::take(&mut page));
                (bytes, weight) = (0, 0);
                has_message = false;
            }
            has_message |= block.iter().any(|e| message_text(e).is_some());
            bytes += size;
            weight += weighs;
            page.push(block);
            if cut {
                break;
            }
        }
        pages.push(page);

        // Pages and blocks are newest first here. Reuse the turn already read for attach.
        let mut preview = pages
            .iter()
            .enumerate()
            .find_map(|(i, blocks)| {
                blocks.iter().find_map(|block| block.iter().rev().find_map(message_text)).map(|text| (i, text))
            })
            .and_then(|(i, (who, text))| {
                if i == 0 {
                    return None;
                }
                let mut chars = text.trim().chars();
                let mut shown: String = chars.by_ref().take(PREVIEW_CHARS).collect();
                if chars.next().is_some() {
                    shown.push('…');
                }
                Some(format!("{who}: {shown}"))
            });
        let mut older = HashMap::new();
        let mut pages = pages.into_iter().rev().peekable();
        let nonce = uuid::Uuid::new_v4().simple();
        while let Some(mut page) = pages.next() {
            page.reverse();
            let latest = pages.peek().is_none();
            let page = SnapshotPage { blocks: page, earlier, preview: if latest { preview.take() } else { None } };
            let data = serde_json::to_value(page).unwrap_or_default();
            if latest {
                return (Self(Rc::new(Held { older, tools })), data);
            }
            let token = format!("snapshot:{nonce}:{}", older.len());
            older.insert(token.clone(), data);
            earlier = Some(token);
        }
        unreachable!("at least one snapshot page")
    }

    pub(super) fn read(&self, args: &Value) -> Result<Value, String> {
        if let Some(token) = args["tool"].as_str() {
            return self.0.tools.get(token).cloned().ok_or_else(|| "this tool output is not available".into());
        }
        args["upto"]
            .as_str()
            .and_then(|token| self.0.older.get(token))
            .cloned()
            .ok_or_else(|| "invalid session snapshot cursor".into())
    }
}

/// Replaces tool outputs with stubs and returns the originals by token. Every stub left in `blocks` resolves: a
/// block with an output too large to hold becomes a notice, and the first block past the window's bytes becomes
/// a notice that also stands for everything older.
fn defer_tools(blocks: &mut Vec<Vec<AgentEvent>>) -> HashMap<String, Value> {
    let mut tools = HashMap::new();
    let nonce = uuid::Uuid::new_v4().simple();
    let (mut count, mut held) = (0usize, 0);
    for i in (0..blocks.len()).rev() {
        let mut outputs = Vec::new();
        let (mut size, mut oversized) = (0, false);
        compact_tools(&mut blocks[i], |_, output| {
            let token = format!("snapshot:{nonce}:tool:{count}");
            count += 1;
            let data = serde_json::to_value(output).unwrap_or_default();
            let bytes = data.to_string().len();
            oversized |= bytes > BLOCK_BYTES;
            size += bytes;
            outputs.push((token.clone(), data));
            token
        });
        if oversized {
            blocks[i] = vec![AgentEvent::Notice(OVERSIZED.into())];
        } else if held + size > WINDOW_BYTES {
            blocks[i] = vec![AgentEvent::Notice(PAST_WINDOW.into())];
            blocks.drain(..i);
            break;
        } else {
            held += size;
            tools.extend(outputs);
        }
    }
    tools
}

fn message_text(event: &AgentEvent) -> Option<(&'static str, &str)> {
    let (who, text) = match event {
        AgentEvent::UserPrompt { text, command, .. } => ("You", command.as_ref().unwrap_or(text)),
        AgentEvent::Text(text) => ("Assistant", text),
        _ => return None,
    };
    (!text.trim().is_empty()).then_some((who, text.as_str()))
}

fn sized(blocks: Vec<Vec<AgentEvent>>) -> Vec<(Vec<AgentEvent>, usize)> {
    blocks
        .into_iter()
        .map(|mut block| {
            let mut size = block_bytes(&block);
            if size > BLOCK_BYTES {
                block = vec![AgentEvent::Notice(OVERSIZED.into())];
                size = block_bytes(&block);
            }
            (block, size)
        })
        .collect()
}

fn block_bytes(block: &[AgentEvent]) -> usize {
    serde_json::to_vec(block).map_or(0, |bytes| bytes.len() + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_keeps_tool_clocks_with_their_calls_and_the_turn_clock_outside_the_pages() {
        use mu_base::events::Timing;
        let mut catchup = Catchup::new();
        catchup.event(AgentEvent::TurnMark { leaf: None });
        catchup.event(AgentEvent::TurnStart);
        catchup.event(AgentEvent::Timing(Timing::Turn { started_ms: 100, duration_ms: None }));
        for id in ["first", "second"] {
            catchup.event(AgentEvent::ToolStart {
                id: id.into(),
                name: "bash".into(),
                args: serde_json::json!({}),
                builtin: true,
            });
            catchup.event(AgentEvent::Timing(Timing::Tool { id: id.into(), started_ms: 110, duration_ms: None }));
        }
        catchup.event(AgentEvent::ToolEnd {
            id: "first".into(),
            name: "bash".into(),
            output: mu_base::tool::ToolOutput::ok("done"),
        });
        catchup.event(AgentEvent::Timing(Timing::Tool { id: "first".into(), started_ms: 110, duration_ms: Some(250) }));
        for _ in 0..PAGE_BLOCKS {
            catchup.event(AgentEvent::Notice("progress".into()));
        }
        let (pages, latest) = Pages::attach(&catchup, None, TIMING_WIRE, Default::default());
        let page: SnapshotPage = serde_json::from_value(latest).unwrap();
        assert_eq!(catchup.turn_started_ms(), Some(100));
        assert!(matches!(page.blocks.last().unwrap().as_slice(), [AgentEvent::Notice(_)]));
        let earlier = pages.read(&serde_json::json!({"upto": page.earlier})).unwrap();
        let older: SnapshotPage = serde_json::from_value(earlier).unwrap();
        assert!(
            matches!(older.blocks[0].last(), Some(AgentEvent::Timing(Timing::Tool { id, duration_ms: Some(250), .. })) if id == "first")
        );
        assert!(
            matches!(older.blocks[1].last(), Some(AgentEvent::Timing(Timing::Tool { id, duration_ms: None, .. })) if id == "second")
        );
        let (legacy, latest) = Pages::attach(&catchup, None, TIMING_WIRE - 1, Default::default());
        assert!(!latest.to_string().contains("Timing"));
        assert!(legacy.0.older.values().all(|page| !page.to_string().contains("Timing")));
        catchup.event(AgentEvent::TurnEnd { aborted: false });
        assert_eq!(catchup.turn_started_ms(), None);
        assert_eq!(Pages::attach(&catchup, None, TIMING_WIRE, Default::default()).1["blocks"], serde_json::json!([]));
    }

    #[test]
    fn request_restart_markers_only_reach_snapshots_that_can_decode_them() {
        use mu_base::request::RequestUpdate;
        let mut catchup = Catchup::new();
        catchup.event(AgentEvent::TurnMark { leaf: None });
        catchup.event(AgentEvent::Request(RequestUpdate::Restarted));
        for wire in [REQUEST_WIRE - 1, REQUEST_WIRE] {
            let (_, latest) = Pages::attach(&catchup, None, wire, Default::default());
            let page: SnapshotPage = serde_json::from_value(latest).unwrap();
            assert_eq!(
                page.blocks.iter().flatten().any(|e| matches!(e, AgentEvent::Request(RequestUpdate::Restarted))),
                wire >= REQUEST_WIRE
            );
        }
    }

    #[test]
    fn many_large_tool_results_neither_crowd_out_the_conversation_nor_get_lost() {
        use mu_base::tool::ToolOutput;
        use mu_base::wire::deferred_tool;

        let output = |i: usize| format!("result {i} {}", "x".repeat(30_000));
        let mut catchup = Catchup::new();
        catchup.event(AgentEvent::TurnMark { leaf: None });
        catchup.event(AgentEvent::TurnStart);
        catchup.event(AgentEvent::user_prompt("the question"));
        for i in 0..60 {
            let id = i.to_string();
            catchup.event(AgentEvent::ToolStart {
                id: id.clone(),
                name: "bash".into(),
                args: serde_json::json!({}),
                builtin: true,
            });
            catchup.event(AgentEvent::ToolOutput { id: id.clone(), chunk: output(i) });
            catchup.event(AgentEvent::ToolEnd { id, name: "bash".into(), output: ToolOutput::ok(output(i)) });
        }
        catchup.event(AgentEvent::Text("the answer".into()));

        let (pages, mut data) = Pages::attach(&catchup, None, DEFERRED_TOOLS_WIRE, Default::default());
        let (mut prompts, mut answers, mut results, mut read) = (0, 0, 0, 0);
        loop {
            read += 1;
            assert!(data.to_string().len() < 2 * COMPACT_PAGE_BYTES);
            assert!(!data.to_string().contains(&"x".repeat(30_000)));
            let page: SnapshotPage = serde_json::from_value(data).unwrap();
            for event in page.blocks.iter().flatten() {
                match event {
                    AgentEvent::UserPrompt { .. } => prompts += 1,
                    AgentEvent::Text(_) => answers += 1,
                    AgentEvent::ToolEnd { id, output: stub, .. } => {
                        let token = deferred_tool(stub).expect("a stub");
                        let full = pages.read(&serde_json::json!({"tool": token})).unwrap();
                        let full: ToolOutput = serde_json::from_value(full).unwrap();
                        assert_eq!(full.text, output(id.parse().unwrap()));
                        results += 1;
                    }
                    _ => {}
                }
            }
            let Some(upto) = page.earlier else { break };
            data = pages.read(&serde_json::json!({"upto": upto})).unwrap();
        }
        assert_eq!((prompts, answers, results), (1, 1, 60));
        assert!(read <= 2, "{read} pages for one question and its answer");

        // A peer that does not know the stubs still gets the outputs themselves.
        let (legacy, latest) = Pages::attach(&catchup, None, DEFERRED_TOOLS_WIRE - 1, Default::default());
        let previous = legacy.read(&serde_json::json!({"upto": latest["earlier"]})).unwrap();
        assert!(previous.to_string().contains(&output(59)));
    }

    #[test]
    fn folded_work_can_cross_the_soft_budget_to_reach_the_prompt() {
        let mut blocks = vec![vec![AgentEvent::user_prompt("the question")]];
        blocks.extend((0..250).map(|i| {
            vec![
                AgentEvent::ToolStart {
                    id: i.to_string(),
                    name: "bash".into(),
                    args: serde_json::json!({}),
                    builtin: true,
                },
                AgentEvent::ToolEnd {
                    id: i.to_string(),
                    name: "bash".into(),
                    output: mu_base::tool::ToolOutput::ok("done"),
                },
            ]
        }));
        let tools = defer_tools(&mut blocks);
        let (_, latest) = Pages::paginate(sized(blocks), None, true, tools);
        assert_eq!(latest["blocks"][0][0]["UserPrompt"]["text"], "the question");
    }

    #[test]
    fn every_stub_resolves_when_outputs_exceed_what_the_snapshot_holds() {
        use mu_base::tool::ToolOutput;
        use mu_base::wire::deferred_tool;

        let call = |i: usize, bytes: usize| {
            vec![AgentEvent::ToolEnd {
                id: i.to_string(),
                name: "bash".into(),
                output: ToolOutput::ok("x".repeat(bytes)),
            }]
        };
        let fits = WINDOW_BYTES / 900_000;
        let mut blocks: Vec<_> = (0..fits + 5).map(|i| call(i, 900_000)).collect();
        blocks.push(call(fits + 5, BLOCK_BYTES + 1));
        blocks.push(call(fits + 6, 10));
        let tools = defer_tools(&mut blocks);
        let (pages, mut data) = Pages::paginate(sized(blocks), Some("file".into()), true, tools);

        let (mut shown, mut notices) = (Vec::new(), Vec::new());
        loop {
            let page: SnapshotPage = serde_json::from_value(data).unwrap();
            for event in page.blocks.iter().flatten().rev() {
                match event {
                    AgentEvent::ToolEnd { id, output, .. } => {
                        let token = deferred_tool(output).expect("a stub");
                        pages.read(&serde_json::json!({"tool": token})).expect("a resolvable token");
                        shown.push(id.parse::<usize>().unwrap());
                    }
                    AgentEvent::Notice(text) => notices.push(text.clone()),
                    _ => panic!("expected a tool stub or a retention notice"),
                }
            }
            let upto = page.earlier.expect("the file cursor ends the chain");
            if upto == "file" {
                break;
            }
            data = pages.read(&serde_json::json!({"upto": upto})).unwrap();
        }
        // The small newest output still leaves room for `fits` large ones.
        let kept: Vec<_> = std::iter::once(fits + 6).chain((5..fits + 5).rev()).collect();
        assert_eq!(shown, kept);
        assert_eq!(notices, [OVERSIZED, PAST_WINDOW]);
    }

    #[test]
    fn preview_crosses_pages_without_sending_the_gap_or_changing_the_cursor() {
        let mut blocks = vec![vec![AgentEvent::user_prompt("old")], vec![AgentEvent::Text("界".repeat(500))]];
        blocks.extend((0..PAGE_BLOCKS * 2).map(|_| vec![AgentEvent::Thinking("work".into())]));
        let (pages, latest) = Pages::paginate(sized(blocks), None, false, HashMap::new());
        assert_eq!(latest["preview"], format!("Assistant: {}…", "界".repeat(PREVIEW_CHARS)));
        assert_eq!(latest["blocks"].as_array().unwrap().len(), PAGE_BLOCKS);
        let previous = pages.read(&serde_json::json!({"upto": latest["earlier"]})).unwrap();
        assert!(previous.get("preview").is_none());
        let first = pages.read(&serde_json::json!({"upto": previous["earlier"]})).unwrap();
        assert_eq!(first["blocks"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn preview_is_only_needed_when_conversation_is_off_page() {
        let history = || vec![vec![AgentEvent::user_prompt("hi")], vec![AgentEvent::Thinking("x".repeat(PAGE_BYTES))]];
        let preview = |blocks| Pages::paginate(sized(blocks), None, false, HashMap::new()).1.get("preview").cloned();
        assert_eq!(preview(history()).unwrap(), "You: hi");
        let mut blocks = history();
        blocks.push(vec![AgentEvent::Text("answer".into())]);
        assert!(preview(blocks).is_none());
    }
}
