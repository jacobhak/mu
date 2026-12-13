//! Prompts sent after a delay, once the current turn has ended.
use super::*;
use mu_base::config::parse_duration;
use mu_base::events::wait_text;

struct Entry {
    id: u64,
    due: Instant,
    text: String,
    fired: bool,
}

#[derive(Default)]
pub(super) struct Schedule {
    entries: Vec<Entry>,
    next_id: u64,
}

impl Schedule {
    pub(super) fn pending(&self) -> bool {
        !self.entries.is_empty()
    }

    fn add(&mut self, due: Instant, text: String) -> u64 {
        self.next_id += 1;
        let at = self.entries.partition_point(|entry| entry.due <= due);
        self.entries.insert(at, Entry { id: self.next_id, due, text, fired: false });
        self.next_id
    }

    fn remove_at(&mut self, n: usize) -> Option<Entry> {
        let at = n.checked_sub(1)?;
        (at < self.entries.len()).then(|| self.entries.remove(at))
    }

    fn fire(&mut self, id: u64) -> Option<&str> {
        let entry = self.entries.iter_mut().find(|entry| entry.id == id)?;
        if entry.fired {
            return None;
        }
        entry.fired = true;
        Some(&entry.text)
    }

    fn take_fired(&mut self) -> Option<Entry> {
        let at = self.entries.iter().position(|entry| entry.fired)?;
        Some(self.entries.remove(at))
    }

    fn rows(&self, now: Instant) -> Vec<String> {
        self.entries
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let when = if entry.fired {
                    "waiting for the turn to end".to_string()
                } else {
                    let left = entry.due.saturating_duration_since(now);
                    let secs = left.as_secs().saturating_add(u64::from(left.subsec_nanos() > 0));
                    format!("in {}", wait_text(Duration::from_secs(secs)))
                };
                format!("{} · {when} · {}", i + 1, entry.text.replace('\n', " "))
            })
            .collect()
    }
}

impl SessionView {
    pub(super) fn schedule_cmd(&mut self, arg: &str, window: &mut Window, cx: &mut Context<Self>) {
        let arg = arg.trim();
        let (verb, rest) = arg.split_once(char::is_whitespace).map_or((arg, ""), |(a, b)| (a, b.trim()));
        match verb {
            "" | "list" => {
                let rows = self.schedule.rows(Instant::now());
                if rows.is_empty() { self.notice("No scheduled prompts") } else { self.notice(&rows.join("\n")) }
            }
            "cancel" => match rest {
                "" | "all" => {
                    let n = self.schedule.entries.len();
                    self.schedule.entries.clear();
                    if n == 0 {
                        self.notice("No scheduled prompts")
                    } else {
                        self.notice(&format!(
                            "Cancelled {}",
                            ux::copy::count(n, "scheduled prompt", "scheduled prompts")
                        ))
                    }
                }
                n => match n.parse::<usize>() {
                    Ok(n) => match self.schedule.remove_at(n) {
                        Some(entry) => self.notice(&format!("Cancelled: {}", entry.text.lines().next().unwrap_or(""))),
                        None => self.error(&format!("Usage: /schedule cancel [N|all]; {n:?} is not a pending prompt")),
                    },
                    Err(error) => {
                        self.error(&format!("Usage: /schedule cancel [N|all]; {n:?} is not a pending prompt: {error}"))
                    }
                },
            },
            delay => {
                let usage = "Usage: /schedule <delay> <prompt> | list | cancel [N|all]; the delay is a duration such as 10m or 1h30m";
                let Some(duration) = parse_duration(delay).filter(|d| *d > Duration::ZERO) else {
                    return self.error(&format!("{usage}: {delay:?} is not one"));
                };
                let Some(due) = Instant::now().checked_add(duration) else {
                    return self.error("Usage: /schedule <delay> <prompt>: the delay is too long");
                };
                if rest.is_empty() {
                    return self.error("Usage: /schedule <delay> <prompt>: the prompt to send is missing");
                }
                if self.draft.is_some() || self.ended || self.session.is_none() {
                    return self.notice("Not connected: a prompt cannot be scheduled");
                }
                let id = self.schedule.add(due, rest.to_string());
                self.notice(&format!("Scheduled in {}: {rest}", wait_text(duration)));
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(duration).await;
                    ux::gone::update_in(&this, cx, |this, window, cx| {
                        if let Some(text) = this.schedule.fire(id) {
                            if this.agent.running {
                                let first = text.lines().next().unwrap_or("").to_string();
                                this.notice(&format!("Scheduled prompt due; sent when the turn ends: {first}"));
                            }
                            this.settle(window, cx);
                        }
                    });
                })
                .detach();
            }
        }
    }

    pub(super) fn deliver_scheduled(&mut self) {
        if self.agent.running || self.agent.catching_up {
            return;
        }
        while let Some(entry) = self.schedule.take_fired() {
            if self.agent.status.model_id.is_empty() {
                self.error(&format!("Scheduled prompt dropped: no model chosen: sign in with /login if you have not, then use the model chip\n{}", entry.text));
                continue;
            }
            let command = if self.agent.running {
                Command::FollowUp(UserInput::from(entry.text.clone()))
            } else {
                Command::Prompt(UserInput::from(entry.text.clone()))
            };
            if self.send(command) {
                self.agent.running = true;
            } else {
                self.error(&format!("Scheduled prompt dropped: the message was not sent\n{}", entry.text));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_ordered_and_cancelled_by_list_position() {
        let now = Instant::now();
        let mut schedule = Schedule::default();
        schedule.add(now + Duration::from_secs(120), "later".into());
        schedule.add(now + Duration::from_secs(60), "first\nline".into());
        assert_eq!(schedule.rows(now), ["1 · in 1m · first line", "2 · in 2m · later"]);
        assert!(schedule.remove_at(0).is_none());
        assert_eq!(schedule.remove_at(1).unwrap().text, "first\nline");
        assert_eq!(schedule.rows(now), ["1 · in 2m · later"]);
    }

    #[test]
    fn timers_for_cancelled_entries_do_not_fire_or_affect_new_entries() {
        let now = Instant::now();
        let mut schedule = Schedule::default();
        let cancelled = schedule.add(now, "cancelled".into());
        assert_eq!(schedule.remove_at(1).unwrap().text, "cancelled");
        let pending = schedule.add(now, "pending".into());
        assert_ne!(cancelled, pending);
        assert!(schedule.fire(cancelled).is_none());
        assert!(schedule.take_fired().is_none());
        assert_eq!(schedule.fire(pending), Some("pending"));
        assert!(schedule.fire(pending).is_none());
        assert_eq!(schedule.take_fired().unwrap().text, "pending");
        assert!(schedule.fire(pending).is_none());
    }

    #[test]
    fn fired_entries_are_delivered_in_deadline_order_without_taking_future_entries() {
        let now = Instant::now();
        let mut schedule = Schedule::default();
        let later = schedule.add(now + Duration::from_secs(2), "later".into());
        let first = schedule.add(now, "first".into());
        let same_deadline = schedule.add(now, "second".into());
        assert_eq!(schedule.fire(later), Some("later"));
        assert_eq!(schedule.fire(same_deadline), Some("second"));
        assert_eq!(schedule.take_fired().unwrap().text, "second");
        assert_eq!(schedule.take_fired().unwrap().text, "later");
        assert!(schedule.take_fired().is_none());
        assert_eq!(schedule.fire(first), Some("first"));
        assert_eq!(schedule.take_fired().unwrap().text, "first");
    }

    #[test]
    fn clearing_entries_invalidates_their_timers() {
        let now = Instant::now();
        let mut schedule = Schedule::default();
        let first = schedule.add(now, "first".into());
        let second = schedule.add(now, "second".into());
        assert_eq!(schedule.fire(first), Some("first"));
        schedule.entries.clear();
        assert!(schedule.fire(first).is_none());
        assert!(schedule.fire(second).is_none());
        assert!(schedule.take_fired().is_none());
        assert!(schedule.rows(now).is_empty());
    }

    #[test]
    fn fired_entries_show_they_are_waiting() {
        let now = Instant::now();
        let mut schedule = Schedule::default();
        schedule.add(now, "prompt".into());
        schedule.entries[0].fired = true;
        assert_eq!(schedule.rows(now), ["1 · waiting for the turn to end · prompt"]);
    }
}
