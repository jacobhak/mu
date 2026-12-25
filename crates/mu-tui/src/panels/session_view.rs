//! A stored conversation as transcript lines, for the jobs panel's view of a subagent's session. It
//! is the live transcript fed the stored history, so a subagent reads like the main session.

#[cfg(test)]
use crate::text::line::Line;
#[cfg(test)]
use mu_base::message::Message;

/// `messages` drawn at `width` columns. A tool call without a result yet (the subagent is still
/// running it) shows as a call in progress.
#[cfg(test)]
pub fn lines(messages: &[Message], width: usize, home: Option<&str>) -> Vec<Line> {
    let mut out = Vec::new();
    crate::app::HistoryRender::new(width, home, 0).update(messages, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::line::{line_text, line_width};
    use serde::Deserialize;
    use serde_json::{Value, json};

    fn msg(v: Value) -> Message {
        Message::deserialize(v).unwrap()
    }

    fn user(t: &str) -> Message {
        msg(json!({"role":"user","content":t,"timestamp":1}))
    }

    fn assistant(content: Value) -> Message {
        msg(json!({"role":"assistant","content":content,"api":"a","provider":"p","model":"m",
            "usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"total":0.0}},
            "stopReason":"stop","timestamp":2}))
    }

    fn call(id: &str, path: &str) -> Value {
        json!({"type":"toolCall","id":id,"name":"read","arguments":{"path":path}})
    }

    fn result(id: &str, text: &str) -> Message {
        msg(json!({"role":"toolResult","toolCallId":id,"toolName":"read",
            "content":[{"type":"text","text":text}],"isError":false,"timestamp":3}))
    }

    fn text(ls: &[Line]) -> String {
        ls.iter().map(line_text).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn prompt_reply_and_a_finished_tool_call_are_all_drawn() {
        let ms = vec![
            user("Find the bug"),
            assistant(json!([{"type":"text","text":"Looking."}, call("c1", "src/a.rs")])),
            result("c1", "fn main() {}"),
            assistant(json!([{"type":"text","text":"Found **it**."}])),
        ];
        let t = text(&lines(&ms, 80, None));
        assert!(t.contains("Find the bug"), "{t}");
        assert!(t.contains("Looking."), "{t}");
        assert!(t.contains("Read src/a.rs"), "{t}");
        assert!(t.contains("Found it."), "markdown is rendered: {t}");
    }

    #[test]
    fn a_call_without_a_result_is_shown_as_running() {
        let ms = vec![user("go"), assistant(json!([call("c1", "src/b.rs")]))];
        let t = text(&lines(&ms, 80, None));
        assert!(t.contains("◌") && t.contains("src/b.rs"), "{t}");
    }

    #[test]
    fn a_stored_completed_foreground_bash_result_keeps_its_output_and_footer() {
        let mut out = mu_base::tool::ToolOutput::ok("the output\nexit 3");
        out.meta = Some(mu_base::tool::ToolMeta::Bash(mu_base::tool::BashMeta {
            output_end: "the output\n".len(),
            exit_code: Some(3),
            artifact: Some(2),
            ..Default::default()
        }));
        let stored = out.stored_details();
        let ms = vec![
            user("make it"),
            msg(json!({"role":"assistant","content":[{"type":"toolCall","id":"b1","name":"bash",
                "arguments":{"command":"make"}}],"api":"a","provider":"p","model":"m",
                "usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"total":0.0}},
                "stopReason":"toolUse","timestamp":2})),
            msg(json!({"role":"toolResult","toolCallId":"b1","toolName":"bash",
                "content":[{"type":"text","text":"the output\nexit 3"}],"isError":false,"timestamp":3,
                "details":stored})),
        ];
        let t = text(&lines(&ms, 80, None));
        assert!(t.contains("the output"), "no historical job snapshot is needed: {t}");
        assert!(t.contains("artifact://2") && t.contains("Exit: 3"), "{t}");
    }

    #[test]
    fn thinking_is_a_marker_with_its_time_not_the_text() {
        let ms = vec![assistant(json!([
            {"type":"thinking","thinking":"secret plans","secs":5},
            {"type":"text","text":"ok"}
        ]))];
        let t = text(&lines(&ms, 80, None));
        assert!(t.contains("◇ Thought for 5s") && !t.contains("secret plans"), "{t}");
    }

    #[test]
    fn what_a_live_session_announced_reads_the_same_here() {
        let ms = vec![
            user(
                "<system-notice>\nBackground job scout-1 has completed. Resume your work using the result below.\n## r\n</system-notice>",
            ),
            user("<mu-notify from=\"steward\" at=\"T\">\nhi there\n</mu-notify>"),
        ];
        let t = text(&lines(&ms, 80, None));
        assert!(t.contains("job results delivered: scout-1"), "{t}");
        assert!(t.contains("mu notify from steward: hi there"), "{t}");
        assert!(!t.contains("system-notice"), "{t}");
    }

    #[test]
    fn appending_messages_draws_the_same_as_drawing_them_all_at_once() {
        let plugin = msg(json!({"role":"toolResult","toolCallId":"c2","toolName":"read",
            "content":[{"type":"text","text":"from a plugin"}],"isError":false,"timestamp":3,
            "details":{"builtin":false}}));
        let ms = [
            user("Find the bug"),
            assistant(json!([{"type":"thinking","thinking":"hm","secs":2}])),
            assistant(json!([{"type":"text","text":"Looking."}, call("c1", "src/a.rs")])),
            result("c1", "fn main() {}"),
            assistant(json!([call("c2", "src/b.rs")])),
            plugin,
            assistant(json!([{"type":"text","text":"Found **it**."}])),
        ];
        for step in [1, 2, 3] {
            let mut render = crate::app::HistoryRender::new(80, None, 0);
            let mut out = Vec::new();
            let mut n = 0;
            while n < ms.len() {
                n = (n + step).min(ms.len());
                render.update(&ms[..n], &mut out);
                assert_eq!(text(&out), text(&lines(&ms[..n], 80, None)), "step {step}, {n} messages");
            }
        }
    }

    #[test]
    fn nothing_is_wider_than_the_width_and_empty_input_is_empty() {
        assert!(lines(&[], 40, None).is_empty());
        let ms = vec![user(&"word ".repeat(50)), assistant(json!([{"type":"text","text":"x ".repeat(80)}]))];
        for w in [10, 30, 80] {
            for l in lines(&ms, w, None) {
                assert!(line_width(&l) <= w, "width {w}: {:?}", line_text(&l));
            }
        }
    }
}
