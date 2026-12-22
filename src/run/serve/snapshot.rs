use mu_base::catchup::Catchup;
use mu_base::events::AgentEvent;
use mu_base::wire::{SnapshotPage, events_size, without_image_data};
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

/// The immutable pages between the latest page and the cursor for the rest of the session file.
#[derive(Clone)]
pub(super) struct Pages(Rc<HashMap<String, Value>>);

impl Pages {
    pub(super) fn attach(catchup: &Catchup, path: Option<&Path>, timings: bool) -> (Self, Value) {
        let (mut history, earlier) = match (path, catchup.turn_base()) {
            (None, _) | (_, Some(None)) => (Vec::new(), None),
            (Some(path), base) => if timings {
                format::timed_history_page(path, base.flatten(), PAGE_BYTES, events_size)
            } else {
                format::history_page(path, base.flatten(), PAGE_BYTES, events_size)
            }
            .unwrap_or_default(),
        };
        history.iter_mut().for_each(without_image_data);
        let mut blocks = catchup.snapshot_blocks(history);
        if !timings {
            blocks.retain_mut(|block| {
                block.retain(|e| !matches!(e, AgentEvent::Timing(_)));
                !block.is_empty()
            });
        }
        Self::paginate(sized(blocks), earlier)
    }

    fn paginate(blocks: Vec<(Vec<AgentEvent>, usize)>, mut earlier: Option<String>) -> (Self, Value) {
        let mut pages = Vec::new();
        let mut page = Vec::new();
        let (mut bytes, mut held) = (0, 0);
        for (i, (mut block, mut size)) in blocks.into_iter().rev().enumerate() {
            let cut = i >= WINDOW_BLOCKS || held + size > WINDOW_BYTES;
            if cut {
                block = vec![AgentEvent::Notice("Some older transcript blocks are not shown".into())];
                size = block_bytes(&block);
            }
            held += size;
            // A single large block takes a page by itself, so no page starts halfway through a block.
            if !page.is_empty() && (page.len() >= PAGE_BLOCKS || bytes + size > PAGE_BYTES) {
                pages.push(std::mem::take(&mut page));
                bytes = 0;
            }
            bytes += size;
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
                return (Self(Rc::new(older)), data);
            }
            let token = format!("snapshot:{nonce}:{}", older.len());
            older.insert(token.clone(), data);
            earlier = Some(token);
        }
        unreachable!("at least one snapshot page")
    }

    pub(super) fn read(&self, args: &Value) -> Result<Value, String> {
        args["upto"]
            .as_str()
            .and_then(|token| self.0.get(token))
            .cloned()
            .ok_or_else(|| "invalid session snapshot cursor".into())
    }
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
                block = vec![AgentEvent::Notice("An oversized transcript block is not shown".into())];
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
        let (pages, latest) = Pages::attach(&catchup, None, true);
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
        let (legacy, latest) = Pages::attach(&catchup, None, false);
        assert!(!latest.to_string().contains("Timing"));
        assert!(legacy.0.values().all(|page| !page.to_string().contains("Timing")));
        catchup.event(AgentEvent::TurnEnd { aborted: false });
        assert_eq!(catchup.turn_started_ms(), None);
        assert_eq!(Pages::attach(&catchup, None, true).1["blocks"], serde_json::json!([]));
    }

    #[test]
    fn preview_crosses_pages_without_sending_the_gap_or_changing_the_cursor() {
        let mut blocks = vec![vec![AgentEvent::user_prompt("old")], vec![AgentEvent::Text("界".repeat(500))]];
        blocks.extend((0..PAGE_BLOCKS * 2).map(|_| vec![AgentEvent::Thinking("work".into())]));
        let (pages, latest) = Pages::paginate(sized(blocks), None);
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
        assert_eq!(Pages::paginate(sized(history()), None).1["preview"], "You: hi");
        let mut blocks = history();
        blocks.push(vec![AgentEvent::Text("answer".into())]);
        assert!(Pages::paginate(sized(blocks), None).1.get("preview").is_none());
    }
}
