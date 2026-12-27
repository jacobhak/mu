//! A subagent's own transcript in a tile beside the session (Enter opens a job): its title and host
//! in the header, its blocks below. Read-only, so it has no composer. Its conversation is an `AgentView` fed the stored
//! messages: the tail of its session file, which the host reads by page (`history_page`), so a long subagent session
//! is never held whole.
use super::plan::call;
use super::transcript::{self, Toggle, TranscriptState};
use super::{ViewCtx, dim, separator, text};
use crate::bridge::HostProxy;
use crate::theme::{metrics, ty};
use crate::ux::press;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, div};
use mu_base::events::AgentEvent;
#[cfg(any(test, feature = "shots"))]
use mu_base::message::{Message, history_events};
use mu_front::agent_view::AgentView;
use mu_front::host::history::{HISTORY_PAGE, Page, PageArgs};
use mu_front::limits::CATCHUP_BYTES;
use std::path::{Path, PathBuf};

/// The transcript of one subagent: its title and host, and its conversation.
pub struct Sub {
    pub title: String,
    pub host: String,
    pub view: AgentView,
}

impl Sub {
    /// The conversation `messages` (a stored session's) as a view, with thinking shown as the tile's default.
    #[cfg(any(test, feature = "shots"))]
    pub fn from_messages(title: &str, host: &str, messages: &[Message], show_thinking: bool) -> Sub {
        let mut view = AgentView::new(show_thinking, false);
        for e in history_events(messages) {
            // gate: allow(swallowed-error) replaying a stored history: the effects (notifications, requests) are not wanted
            let _ = view.on_event(e);
        }
        Sub { title: title.into(), host: host.into(), view }
    }

    /// The conversation `events` (a page of a session's history) as a view.
    pub fn from_events(
        title: &str,
        host: &str,
        blobs: mu_common::paths::Home,
        events: Vec<AgentEvent>,
        show_thinking: bool,
    ) -> Sub {
        let mut view = AgentView::new(show_thinking, false).with_blobs(blobs);
        for e in events {
            // gate: allow(swallowed-error) replaying a stored history: the effects (notifications, requests) are not wanted
            let _ = view.on_event(e);
        }
        Sub { title: title.into(), host: host.into(), view }
    }
}

/// The tail of a subagent's session file, read from the host: the events of its last turns.
pub async fn load(host: &HostProxy, path: PathBuf) -> Result<Vec<AgentEvent>, String> {
    let args = PageArgs { session: path, upto: None, budget: CATCHUP_BYTES, usage: true, compact: false, tool: None };
    let page: Page = call(host, HISTORY_PAGE, &args).await?;
    Ok(page.events)
}

/// The file's name, for a subagent whose session file the caller has only the path of.
pub fn title_of(path: &Path) -> String {
    // gate: allow(swallowed-error) a path without a name has no title: an empty string
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(feature = "shots")]
pub fn view(c: &ViewCtx, sub: &Sub, st: &TranscriptState, toggle: &Toggle) -> AnyElement {
    view_with(c, sub, st, toggle, None)
}

pub fn view_with(
    c: &ViewCtx,
    sub: &Sub,
    st: &TranscriptState,
    toggle: &Toggle,
    scroll: Option<&gpui::ScrollHandle>,
) -> AnyElement {
    let t = c.t;
    let header = text(t, ty::BODY)
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::GRID))
        .h(pt(metrics::ROW_H))
        .px(pt(metrics::PAD))
        .child(press::truncated(
            "subagent-title",
            div().flex_1().font_weight(ty::BODY.emphasized).child(sub.title.clone()),
            sub.title.clone(),
        ))
        .child(div().flex_none().text_color(t.secondary).child(sub.host.clone()));
    let root =
        div().flex().flex_col().size_full().min_h_0().child(div().flex_none().child(header)).child(separator(t)).child(
            div().flex_1().min_h_0().child(
                div()
                    .id("subtranscript")
                    .size_full()
                    .overflow_y_scroll()
                    .when_some(scroll, |d, h| d.track_scroll(h))
                    .child(transcript::view(c, &sub.view, st, toggle)),
            ),
        );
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
