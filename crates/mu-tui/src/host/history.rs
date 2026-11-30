//! `history_page`: stored history by page, for a client that holds only the tail of a conversation.

use super::local::{Local, Registry};
use super::{Answer, pending};
use mu_front::host::history::{PAGE_MAX, Page, PageArgs};
use std::rc::Rc;

pub use mu_front::host::history::HISTORY_PAGE;

pub(super) fn register(r: &mut Registry) {
    r.add(HISTORY_PAGE, |_: &Rc<Local>, args| -> Answer {
        pending(args, |a: PageArgs| async move {
            tokio::task::spawn_blocking(move || read(&a)).await.map_err(|e| e.to_string())?
        })
    });
}

fn read(a: &PageArgs) -> Result<Page, String> {
    let loaded = mu_session::session::format::load(&a.session).map_err(|e| format!("cannot read the session: {e}"))?;
    let (mut events, earlier) = mu_base::message::history_page(
        &loaded.messages,
        &loaded.entry_ids,
        a.upto.as_deref(),
        a.budget.min(PAGE_MAX),
        mu_base::wire::events_size,
    );
    // Images go as metadata: a client that shows one asks for its bytes (`image_bytes`).
    events.iter_mut().for_each(mu_base::wire::without_image_data);
    Ok(Page { events, earlier })
}
