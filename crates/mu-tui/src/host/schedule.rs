//! The live scheduler. Its event loop decides when due prompts can go out.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mu_base::events::wait_text;
use mu_front::host::schedule::{Request, Row, Status, validate};
use tokio::sync::Notify;

const MAX_SCHEDULES: usize = 32;
const MAX_PROMPT_BYTES: usize = 256 << 10;

#[derive(Clone, Default)]
pub struct Schedule(Rc<Inner>);

#[derive(Default)]
struct Inner {
    entries: RefCell<Vec<Entry>>,
    changed: Notify,
}

struct Entry {
    id: String,
    prompt: String,
    delay: String,
    duration: Duration,
    state: State,
}

#[derive(Clone, Copy)]
enum State {
    Scheduled(Instant),
    Waiting(Instant),
    Paused(Duration),
}

impl State {
    fn due(self) -> Option<Instant> {
        match self {
            Self::Scheduled(due) | Self::Waiting(due) => Some(due),
            Self::Paused(_) => None,
        }
    }

    fn remaining(self, now: Instant) -> Duration {
        match self {
            Self::Scheduled(due) => due.saturating_duration_since(now),
            Self::Waiting(_) => Duration::ZERO,
            Self::Paused(left) => left,
        }
    }

    fn status(self) -> Status {
        match self {
            Self::Scheduled(_) => Status::Scheduled,
            Self::Waiting(_) => Status::Waiting,
            Self::Paused(_) => Status::Paused,
        }
    }
}

impl Schedule {
    pub fn call(&self, request: Request, now: Instant) -> Result<Vec<Row>, String> {
        match request {
            Request::List {} => {}
            Request::Create { delay, prompt } => self.add(&delay, &prompt, now)?,
            Request::Edit { id, delay, prompt } => {
                let duration = validate(&delay, &prompt)?;
                let mut entries = self.0.entries.borrow_mut();
                let at = position(&entries, &id)?;
                check_capacity(&entries, &prompt, Some(at))?;
                let entry = &mut entries[at];
                if duration != entry.duration {
                    entry.state = match entry.state {
                        State::Paused(_) => State::Paused(duration),
                        _ => State::Scheduled(deadline(now, duration)?),
                    };
                }
                entry.prompt = prompt;
                entry.delay = delay.trim().into();
                entry.duration = duration;
                self.0.changed.notify_one();
            }
            Request::SetPaused { id, paused } => {
                let mut entries = self.0.entries.borrow_mut();
                let at = position(&entries, &id)?;
                let state = &mut entries[at].state;
                match (*state, paused) {
                    (State::Paused(left), false) => *state = State::Scheduled(deadline(now, left)?),
                    (State::Scheduled(_) | State::Waiting(_), true) => *state = State::Paused(state.remaining(now)),
                    _ => {}
                }
                self.0.changed.notify_one();
            }
            Request::Remove { id } => {
                let mut entries = self.0.entries.borrow_mut();
                let at = position(&entries, &id)?;
                entries.remove(at);
                self.0.changed.notify_one();
            }
        }
        Ok(self.rows(now))
    }

    pub(crate) fn add(&self, delay: &str, prompt: &str, now: Instant) -> Result<(), String> {
        let duration = validate(delay, prompt)?;
        let mut entries = self.0.entries.borrow_mut();
        check_capacity(&entries, prompt, None)?;
        entries.push(Entry {
            id: uuid::Uuid::new_v4().to_string(),
            prompt: prompt.into(),
            delay: delay.trim().into(),
            duration,
            state: State::Scheduled(deadline(now, duration)?),
        });
        self.0.changed.notify_one();
        Ok(())
    }

    pub(crate) fn rows(&self, now: Instant) -> Vec<Row> {
        let entries = self.0.entries.borrow();
        order(&entries)
            .into_iter()
            .map(|at| {
                let e = &entries[at];
                let left = e.state.remaining(now);
                let secs = left.as_secs().saturating_add(u64::from(left.subsec_nanos() > 0));
                Row {
                    id: e.id.clone(),
                    prompt: e.prompt.clone(),
                    delay: e.delay.clone(),
                    remaining: wait_text(Duration::from_secs(secs)),
                    status: e.state.status(),
                }
            })
            .collect()
    }

    pub fn is_empty(&self) -> bool {
        self.0.entries.borrow().is_empty()
    }

    pub fn clear(&self) -> usize {
        let mut entries = self.0.entries.borrow_mut();
        let n = entries.len();
        entries.clear();
        self.0.changed.notify_one();
        n
    }

    pub(crate) fn remove_at(&self, n: usize) -> Option<String> {
        let mut entries = self.0.entries.borrow_mut();
        let &at = order(&entries).get(n.checked_sub(1)?)?;
        self.0.changed.notify_one();
        Some(entries.remove(at).prompt)
    }

    /// Waits for either a change from another frontend or the next deadline, without leaving old timers behind.
    pub async fn wake(&self) {
        let due = self
            .0
            .entries
            .borrow()
            .iter()
            .filter_map(|e| match e.state {
                State::Scheduled(due) => Some(due),
                _ => None,
            })
            .min();
        tokio::select! {
            _ = self.0.changed.notified() => {}
            () = async {
                match due {
                    Some(due) => tokio::time::sleep_until(due.into()).await,
                    None => std::future::pending().await,
                }
            } => {}
        }
    }

    /// Marks only deadlines that are still current. Pausing, editing or removing prevents an old wake firing.
    pub fn mark_due(&self, now: Instant) -> Vec<String> {
        let mut entries = self.0.entries.borrow_mut();
        let mut heads = Vec::new();
        for at in order(&entries) {
            let e = &mut entries[at];
            if let State::Scheduled(due) = e.state
                && due <= now
            {
                e.state = State::Waiting(due);
                heads.push(e.prompt.lines().next().unwrap_or_default().into());
            }
        }
        heads
    }

    pub fn take_due(&self) -> Option<String> {
        let mut entries = self.0.entries.borrow_mut();
        let at = order(&entries).into_iter().find(|&at| matches!(entries[at].state, State::Waiting(_)))?;
        Some(entries.remove(at).prompt)
    }
}

fn order(entries: &[Entry]) -> Vec<usize> {
    let mut order: Vec<_> = (0..entries.len()).collect();
    order.sort_by_key(|&at| (entries[at].state.due().is_none(), entries[at].state.due()));
    order
}

fn deadline(now: Instant, delay: Duration) -> Result<Instant, String> {
    now.checked_add(delay).ok_or_else(|| "The delay is too long".into())
}

fn position(entries: &[Entry], id: &str) -> Result<usize, String> {
    entries.iter().position(|e| e.id == id).ok_or_else(|| "That prompt is no longer scheduled".into())
}

fn check_capacity(entries: &[Entry], prompt: &str, replacing: Option<usize>) -> Result<(), String> {
    if replacing.is_none() && entries.len() >= MAX_SCHEDULES {
        return Err("Too many scheduled prompts".into());
    }
    let bytes =
        entries.iter().enumerate().filter(|(at, _)| Some(*at) != replacing).map(|(_, e)| e.prompt.len()).sum::<usize>();
    if bytes + prompt.len() > MAX_PROMPT_BYTES {
        return Err("The scheduled prompts exceed 256 KiB in total".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_edit_pause_resume_and_remove_invalidate_old_deadlines() {
        let clock = Instant::now();
        let at = |s| clock + Duration::from_secs(s);
        let schedule = Schedule::default();
        let call = |request, sec| schedule.call(request, at(sec)).unwrap();
        let rows = call(Request::Create { delay: "10s".into(), prompt: "old".into() }, 0);
        let id = rows[0].id.clone();
        let paused = |paused| Request::SetPaused { id: id.clone(), paused };
        let rows = call(paused(true), 4);
        assert_eq!((rows[0].status, rows[0].remaining.as_str()), (Status::Paused, "6s"));
        assert!(schedule.mark_due(at(15)).is_empty());
        assert!(schedule.take_due().is_none());
        let rows =
            call(Request::Edit { id: id.clone(), delay: "20s".into(), prompt: "/compact\nliterally".into() }, 16);
        assert_eq!((rows[0].status, rows[0].remaining.as_str()), (Status::Paused, "20s"));
        let rows = call(paused(false), 20);
        assert_eq!(rows[0].status, Status::Scheduled);
        assert!(schedule.mark_due(at(39)).is_empty());
        assert_eq!(schedule.mark_due(at(40)), ["/compact"]);
        assert_eq!(call(Request::List {}, 40)[0].status, Status::Waiting);
        call(paused(true), 41);
        assert!(schedule.take_due().is_none());
        call(paused(false), 42);
        schedule.mark_due(at(42));
        assert_eq!(schedule.take_due().as_deref(), Some("/compact\nliterally"));
        assert!(schedule.take_due().is_none());
        assert!(schedule.call(Request::Remove { id }, at(43)).is_err());
        let rows = call(Request::Create { delay: "1s".into(), prompt: "remove me".into() }, 43);
        assert!(call(Request::Remove { id: rows[0].id.clone() }, 43).is_empty());
        assert!(schedule.mark_due(at(44)).is_empty());
    }

    #[test]
    fn schedule_rejects_bad_requests_and_leaves_existing_prompts_unchanged() {
        use mu_front::host::schedule::{OBSERVER_ERROR, WIRE};
        use serde_json::json;

        let now = Instant::now();
        let schedule = Schedule::default();
        let create = json!({"action":"create","delay":"10m","prompt":"sample prompt"});
        assert_eq!(Request::from_call(create.clone(), WIRE, false).unwrap_err(), OBSERVER_ERROR);
        assert!(Request::from_call(create.clone(), WIRE - 1, true).is_err());
        assert!(Request::from_call(json!({"action":"list","path":"/tmp/no"}), WIRE, false).is_err());
        let listed = Request::from_call(json!({"action":"list"}), WIRE, false).unwrap();
        assert!(schedule.call(listed, now).unwrap().is_empty());
        let before = schedule.call(Request::from_call(create, WIRE, true).unwrap(), now).unwrap();
        for (delay, prompt) in [("0m", "x"), ("soon", "x"), ("1m", "\n  ")] {
            assert!(
                schedule
                    .call(Request::Edit { id: before[0].id.clone(), delay: delay.into(), prompt: prompt.into() }, now)
                    .is_err()
            );
        }
        assert_eq!(schedule.call(Request::List {}, now).unwrap(), before);
    }
}
