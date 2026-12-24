//! `history_page`: stored history by page, for a client that holds only the tail of a conversation.

use super::local::{Local, Registry};
use super::{Answer, pending};
use mu_base::tool::ToolOutput;
use mu_front::host::history::{PAGE_MAX, Page, PageArgs};
use mu_session::session::format::{compact_history_page, history_page, stored_tool_result, timed_history_page};
use std::rc::Rc;

pub use mu_front::host::history::HISTORY_PAGE;

/// What a `compact` page holds, as `conversation_size` counts it.
const COMPACT_BUDGET: usize = 24 * 1024;

#[derive(serde::Deserialize)]
struct Args {
    #[serde(flatten)]
    page: PageArgs,
    #[serde(default)]
    timings: bool,
    /// Ordinary tool results go as stubs, each naming the entry to ask for.
    #[serde(default)]
    compact: bool,
    /// A call id: answer with the result the entry `upto` stores for it, instead of a page.
    tool: Option<String>,
}

#[derive(serde::Serialize)]
#[serde(untagged)]
enum Reply {
    Page(Page),
    Tool(Box<ToolOutput>),
}

pub(super) fn register(r: &mut Registry) {
    r.add(HISTORY_PAGE, |_: &Rc<Local>, args| -> Answer {
        pending(args, |a: Args| async move {
            tokio::task::spawn_blocking(move || read(&a)).await.map_err(|e| e.to_string())?
        })
    });
}

fn read(a: &Args) -> Result<Reply, String> {
    let failed = |e| format!("cannot read the session: {e}");
    let Args { page, timings, compact, tool } = a;
    if let Some(call) = tool {
        let entry = page.upto.as_deref().ok_or("`tool` needs `upto`")?;
        let mut output = stored_tool_result(&page.session, entry, call)
            .map_err(failed)?
            .ok_or_else(|| format!("the session has no result of {call} at {entry}"))?;
        output.images = output.images.iter().map(mu_base::image::metadata).collect();
        return Ok(Reply::Tool(Box::new(output)));
    }
    let upto = page.upto.as_deref();
    let (mut events, earlier) = if *compact {
        compact_history_page(&page.session, upto, page.budget.min(COMPACT_BUDGET), *timings)
    } else {
        let read = if *timings { timed_history_page } else { history_page };
        read(&page.session, upto, page.budget.min(PAGE_MAX), mu_base::wire::events_size)
    }
    .map_err(failed)?;
    // Images go as metadata: a client that shows one asks for its bytes (`image_bytes`).
    events.iter_mut().for_each(mu_base::wire::without_image_data);
    Ok(Reply::Page(Page { events, earlier }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::events::{AgentEvent, Timing};
    use mu_base::message::Message;
    use mu_base::wire::deferred_tool;
    use mu_session::session::file::SessionFile;
    use serde_json::{Value, json};

    fn page(raw: Value) -> Page {
        let Ok(Reply::Page(page)) = read(&serde_json::from_value(raw).unwrap()) else { panic!("expected a page") };
        page
    }

    fn results(page: &Page) -> Vec<&ToolOutput> {
        page.events
            .iter()
            .filter_map(|e| if let AgentEvent::ToolEnd { output, .. } = e { Some(output) } else { None })
            .collect()
    }

    #[test]
    fn a_compact_page_defers_large_results_and_each_token_gets_its_own_back() {
        mu_testutil::home();
        let cwd = mu_testutil::tmp();
        let mut session = SessionFile::create(cwd.path(), None).unwrap();
        let mut say = |m: Value| session.message(&serde_json::from_value::<Message>(m).unwrap()).unwrap();
        // The same call id in two turns, as some providers give.
        let outputs = ["a".repeat(100_000), "b".repeat(100_000)];
        for (i, text) in outputs.iter().enumerate() {
            say(json!({"role":"user","content":format!("question {i}"),"timestamp":1}));
            say(json!({"role":"assistant","content":[{"type":"toolCall","id":"c","name":"bash",
                "arguments":{"command":"ls"}}],"api":"a","provider":"p","model":"m",
                "usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"total":0.0}},
                "stopReason":"toolUse","timestamp":2}));
            say(json!({"role":"toolResult","toolCallId":"c","toolName":"bash",
                "content":[{"type":"text","text":text}],"isError":false,"timestamp":3}));
        }
        let raw = json!({"session": session.path, "upto": null, "budget": 1_000_000});
        assert_eq!(results(&page(raw.clone())).iter().map(|o| &o.text).collect::<Vec<_>>(), [&outputs[0], &outputs[1]]);

        let mut compact = raw.clone();
        compact["compact"] = json!(true);
        let compacted = page(compact);
        // Both turns fit: the budget counts conversation, not tool output.
        assert_eq!(compacted.earlier, None);
        assert!(serde_json::to_string(&compacted.events).unwrap().len() < 24 * 1024);
        let tokens: Vec<_> = results(&compacted).into_iter().map(|o| deferred_tool(o).unwrap().to_owned()).collect();
        assert_eq!(tokens.len(), 2);
        for (token, text) in tokens.iter().zip(&outputs) {
            let mut ask = raw.clone();
            ask["upto"] = json!(token);
            ask["tool"] = json!("c");
            let Ok(Reply::Tool(output)) = read(&serde_json::from_value(ask.clone()).unwrap()) else {
                panic!("expected a result")
            };
            assert_eq!(&output.text, text);
            ask["tool"] = json!("other");
            assert!(read(&serde_json::from_value(ask).unwrap()).is_err());
        }
    }

    #[test]
    fn history_page_requires_a_timings_opt_in() {
        mu_testutil::home();
        let cwd = mu_testutil::tmp();
        let mut session = SessionFile::create(cwd.path(), None).unwrap();
        let cursor = session.message(&Message::user("hello")).unwrap();
        let timing = Timing::Turn { started_ms: 100, duration_ms: Some(50) };
        session.custom("muTiming", serde_json::to_value(&timing).unwrap());
        let raw = json!({"session": session.path, "upto": cursor, "budget": 4096});
        let mut enabled = raw.clone();
        enabled["timings"] = json!(true);
        assert!(matches!(page(enabled).events.last(), Some(AgentEvent::Timing(t)) if t == &timing));
        assert!(matches!(page(raw.clone()).events.last(), Some(AgentEvent::UserPrompt { .. })));
        let mut disabled = raw;
        disabled["timings"] = json!(false);
        assert!(matches!(page(disabled).events.last(), Some(AgentEvent::UserPrompt { .. })));
    }
}
