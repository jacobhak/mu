//! `history_page`: stored history by page, for a client that holds only the tail of a conversation.

use super::local::{Local, Registry};
use super::{Answer, pending};
use mu_front::host::history::{PAGE_MAX, Page, PageArgs};
use mu_session::session::format::{history_page, timed_history_page};
use std::rc::Rc;

pub use mu_front::host::history::HISTORY_PAGE;

#[derive(serde::Deserialize)]
struct Args {
    #[serde(flatten)]
    page: PageArgs,
    #[serde(default)]
    timings: bool,
}

pub(super) fn register(r: &mut Registry) {
    r.add(HISTORY_PAGE, |_: &Rc<Local>, args| -> Answer {
        pending(args, |a: Args| async move {
            tokio::task::spawn_blocking(move || read(&a)).await.map_err(|e| e.to_string())?
        })
    });
}

fn read(a: &Args) -> Result<Page, String> {
    let page = if a.timings { timed_history_page } else { history_page };
    let a = &a.page;
    let (mut events, earlier) = page(&a.session, a.upto.as_deref(), a.budget.min(PAGE_MAX), mu_base::wire::events_size)
        .map_err(|e| format!("cannot read the session: {e}"))?;
    // Images go as metadata: a client that shows one asks for its bytes (`image_bytes`).
    events.iter_mut().for_each(mu_base::wire::without_image_data);
    Ok(Page { events, earlier })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::events::{AgentEvent, Timing};
    use mu_base::message::Message;
    use mu_session::session::file::SessionFile;
    use serde_json::json;

    #[test]
    fn history_page_requires_a_timings_opt_in() {
        mu_testutil::home();
        let cwd = mu_testutil::tmp();
        let mut session = SessionFile::create(cwd.path(), None).unwrap();
        let cursor = session.message(&Message::user("hello")).unwrap();
        let timing = Timing::Turn { started_ms: 100, duration_ms: Some(50) };
        session.custom("muTiming", serde_json::to_value(&timing).unwrap());
        let raw = json!({"session": session.path, "upto": cursor, "budget": 4096});
        let page = |raw| read(&serde_json::from_value(raw).unwrap()).unwrap();
        let mut enabled = raw.clone();
        enabled["timings"] = json!(true);
        assert!(matches!(page(enabled).events.last(), Some(AgentEvent::Timing(t)) if t == &timing));
        assert!(matches!(page(raw.clone()).events.last(), Some(AgentEvent::UserPrompt { .. })));
        let mut disabled = raw;
        disabled["timings"] = json!(false);
        assert!(matches!(page(disabled).events.last(), Some(AgentEvent::UserPrompt { .. })));
    }
}
