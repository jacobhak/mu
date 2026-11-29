//! A subagent's own transcript in a tile beside the session (gui-wireframes 5b, "Enter opens a job"): its title and host
//! in the header, its blocks below. Read-only, so it has no composer. Its conversation is an `AgentView` fed the stored
//! messages: the ones the parent has mirrored (`AgentView::child_messages`), or, for a worker whose file is not here,
//! the host's read of the file (`tail_read`).
use super::plan::call;
use super::transcript::{self, Toggle, TranscriptState};
use super::{ViewCtx, dim, separator, text};
use crate::bridge::HostProxy;
use crate::theme::{metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, div, px};
use mu_base::message::{Message, history_events};
use mu_front::agent_view::AgentView;
use mu_front::host::sessions::{TAIL_READ, TailArgs, TailDelta};
use std::path::{Path, PathBuf};

/// Reads of the file that may run before it is caught up: a session file is read in pieces.
const MAX_READS: usize = 1000;

/// The transcript of one subagent: its title and host, and its conversation.
pub struct Sub {
    pub title: String,
    pub host: String,
    pub view: AgentView,
}

impl Sub {
    /// The conversation `messages` (a stored session's) as a view, with thinking shown as the tile's default.
    pub fn from_messages(title: &str, host: &str, messages: &[Message], show_thinking: bool) -> Sub {
        let mut view = AgentView::new(show_thinking, false);
        for e in history_events(messages) {
            let _ = view.on_event(e);
        }
        Sub { title: title.into(), host: host.into(), view }
    }

    /// The conversation the parent view has mirrored from the subagent's session `file`.
    pub fn from_parent(parent: &AgentView, file: &str, title: &str, host: &str, show_thinking: bool) -> Sub {
        Self::from_messages(title, host, &parent.child_messages(file), show_thinking)
    }
}

/// The stored messages of a subagent's session file, read from the host to the end.
pub async fn load(host: &HostProxy, path: PathBuf) -> Result<Vec<Message>, String> {
    let mut messages = Vec::new();
    let mut offset = 0;
    let mut caught_up = false;
    for _ in 0..MAX_READS {
        let args = TailArgs { path: path.clone(), offset, caught_up, messages: true };
        let d: TailDelta = call(host, TAIL_READ, &args).await?;
        if d.reset {
            messages.clear();
        }
        messages.extend(d.messages);
        offset = d.offset;
        caught_up = d.caught_up;
        if caught_up {
            break;
        }
    }
    Ok(messages)
}

/// The file's name, for a subagent whose session file the caller has only the path of.
pub fn title_of(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn view(c: &ViewCtx, sub: &Sub, st: &TranscriptState, toggle: &Toggle) -> AnyElement {
    let t = c.t;
    let header = text(t, ty::BODY)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::ROW_H))
        .px(px(metrics::PAD))
        .child(div().flex_1().min_w_0().truncate().font_weight(ty::BODY.emphasized).child(sub.title.clone()))
        .child(div().flex_none().text_color(t.secondary).child(sub.host.clone()));
    let root = div()
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .child(div().flex_none().child(header))
        .child(separator(t))
        .child(div().flex_1().min_h_0().child(
            div().id("subtranscript").size_full().overflow_hidden().child(transcript::view(c, &sub.view, st, toggle)),
        ));
    dim(c, root).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use serde_json::{Value, json};

    fn msg(v: Value) -> Message {
        Message::deserialize(v).unwrap()
    }

    #[test]
    fn a_stored_conversation_becomes_the_subagents_blocks() {
        let messages = vec![
            msg(json!({"role":"user","content":"review the diff","timestamp":1})),
            msg(json!({"role":"assistant","content":[{"type":"text","text":"No issues."}],"api":"a","provider":"p",
                "model":"m","usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,
                "cost":{"total":0.0}},"stopReason":"stop","timestamp":2})),
        ];
        let sub = Sub::from_messages("ReviewDiff", "here", &messages, true);
        assert_eq!(sub.view.entries().len(), 2, "the prompt and the reply");
        assert_eq!(sub.title, "ReviewDiff");
    }

    #[test]
    fn a_session_with_no_messages_is_an_empty_transcript() {
        assert!(Sub::from_messages("x", "here", &[], true).view.entries().is_empty());
    }

    #[test]
    fn the_title_is_the_session_file_name() {
        assert_eq!(title_of(Path::new("/s/abc-123.jsonl")), "abc-123");
    }
}
