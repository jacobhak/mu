use mu_base::catchup::Catchup;
use mu_base::events::AgentEvent;
use mu_base::wire::{SnapshotPage, events_size, without_image_data};
use mu_session::session::format;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

const PAGE_BYTES: usize = 24 * 1024;
const PAGE_BLOCKS: usize = 48;
const BLOCK_BYTES: usize = 1024 * 1024;
const WINDOW_BYTES: usize = 16 * 1024 * 1024;
const WINDOW_BLOCKS: usize = 20_000;

/// The immutable pages between the latest page and the cursor for the rest of the session file.
pub(super) struct Pages(HashMap<String, Value>);

impl Pages {
    pub(super) fn attach(catchup: &Catchup, path: Option<&Path>) -> (Self, Value) {
        let (mut history, earlier) = match (path, catchup.turn_base()) {
            (None, _) | (_, Some(None)) => (Vec::new(), None),
            (Some(path), base) => {
                format::history_page(path, base.flatten(), PAGE_BYTES, events_size).unwrap_or_default()
            }
        };
        history.iter_mut().for_each(without_image_data);
        Self::paginate(sized(catchup.snapshot_blocks(history)), earlier)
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

        let mut older = HashMap::new();
        let mut pages = pages.into_iter().rev().peekable();
        let nonce = uuid::Uuid::new_v4().simple();
        while let Some(mut page) = pages.next() {
            page.reverse();
            let data = serde_json::to_value(SnapshotPage { blocks: page, earlier }).unwrap_or_default();
            if pages.peek().is_none() {
                return (Self(older), data);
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
