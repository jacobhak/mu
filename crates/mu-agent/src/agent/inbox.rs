use super::state::Queued;
use super::*;
use mu_session::session::inbox;

impl Agent {
    /// Takes a mid-turn `/compact [focus]` request, if one was queued.
    pub(super) fn take_compact(&mut self) -> Option<Option<String>> {
        self.ports.inbox.borrow_mut().compact.take()
    }

    /// Takes queued steering text and pushes it as user messages. Returns whether any was pending.
    pub(super) fn take_steer(&mut self) -> bool {
        let steer: Vec<UserInput> = {
            let mut ib = self.ports.inbox.borrow_mut();
            ib.urgent = false;
            ib.steer.drain(..).map(|q| q.input).collect()
        };
        if !steer.is_empty() {
            publish(&self.ports.inbox, &self.ports.events);
        }
        let mut delivered = None;
        for mut input in steer {
            if !input.pasted.is_empty() && !self.prepare_pastes(&mut input) {
                continue;
            }
            self.emit(AgentEvent::prompt_of(&input));
            self.push(Message::user_input(&input));
            delivered = Some(input);
        }
        // The newest message decides what the work may do.
        if let Some(input) = &delivered {
            self.user_input_delivered(input);
        }
        delivered.is_some()
    }

    /// Hands finished background jobs to the model as one `<system-notice>` user message.
    /// Returns whether any were pending.
    pub(super) fn take_jobs(&mut self) -> bool {
        let Some(jobs) = &self.tools.jobs else { return false };
        let done = jobs.take_undelivered();
        let matches = jobs.take_matches();
        let still = jobs.take_still_running_for(&[]);
        if !matches.is_empty() {
            for m in &matches {
                let line: String = m.lines.first().map(|l| l.chars().take(80).collect()).unwrap_or_default();
                self.notice(format!("↳ {} output matched: {line}", m.id));
            }
            self.push(Message::user(&jobs::matches_notice(&matches)));
        }
        if !still.is_empty() {
            for s in &still {
                self.notice(format!("↳ {} still running after {}", s.id, s.elapsed));
            }
            self.push(Message::user(&jobs::still_running_notice(&still)));
        }
        if !done.is_empty() {
            self.emit(AgentEvent::JobsDelivered(done.iter().map(|d| d.id.clone()).collect()));
            self.push(Message::user(&jobs::notice(&done)));
        }
        self.flush_job_timings();
        !matches.is_empty() || !still.is_empty() || !done.is_empty()
    }

    /// Is there a `mu notify` message to deliver? `wake`: for a turn nobody asked for, so
    /// messages announced at open (which wait for the next prompt) do not count.
    pub(super) fn notify_pending(&self, wake: bool) -> bool {
        self.mail.notify
            && self.session.is_some()
            && inbox::has_pending(&self.session_id())
            && inbox::pending(&self.session_id())
                .iter()
                .any(|n| !self.mail.seen.contains(&n.name) && !(wake && self.mail.announced.contains(&n.name)))
    }

    /// Hands queued `mu notify` messages to the model as one `<system-notice>` user message and
    /// deletes the files, but only once that message is in the session file.
    pub(super) fn take_notify(&mut self) -> bool {
        if !self.mail.notify || self.session.is_none() || !inbox::has_pending(&self.session_id()) {
            return false;
        }
        let id = self.session_id();
        let notes: Vec<inbox::Note> =
            inbox::pending(&id).into_iter().filter(|n| !self.mail.seen.contains(&n.name)).collect();
        if notes.is_empty() {
            return false;
        }
        for n in &notes {
            let line: String = n.text.lines().next().unwrap_or("").chars().take(80).collect();
            self.notice(format!("↳ mu notify from {}: {line}", n.from));
        }
        self.push(Message::user(&inbox::notice(&notes)));
        let names: Vec<String> = notes.into_iter().map(|n| n.name).collect();
        if self.messages.last_id().is_some() {
            if let Some(s) = &self.session {
                s.sync();
            }
            inbox::remove(&id, &names);
        } else {
            // Not written: keep the files for the next open, but never deliver them twice here.
            self.mail.seen.extend(names);
        }
        true
    }
}

/// Drains steer and follow-up, steer first.
fn take_queue(inbox: &SharedInbox) -> Vec<Queued> {
    let mut ib = inbox.borrow_mut();
    let mut q: Vec<Queued> = ib.steer.drain(..).collect();
    q.extend(ib.follow_up.drain(..));
    q
}

/// Pops one queued prompt for the next pass of a turn (steer before follow-up) and publishes the updated queue.
pub(super) fn take_next(inbox: &SharedInbox, events: &EventTx) -> Option<UserInput> {
    let next = {
        let mut ib = inbox.borrow_mut();
        ib.steer.pop_front().or_else(|| ib.follow_up.pop_front())
    };
    if next.is_some() {
        publish(inbox, events);
    }
    next.map(|q| q.input)
}

/// Drains steer and follow-up and publishes the empty queue to the front end, so a compaction turn
/// can hand queued prompts off to run immediately afterward instead of dropping them.
pub(super) fn take_queued(inbox: &SharedInbox, events: &EventTx) -> Vec<UserInput> {
    let q = take_queue(inbox);
    if !q.is_empty() {
        publish(inbox, events);
    }
    q.into_iter().map(|q| q.input).collect()
}

/// Appends `input` to the steer queue: after earlier steering, and after queued follow-ups, which
/// become steering too.
pub(super) fn steer_input(mut input: Queued, inbox: &SharedInbox, events: &EventTx) {
    {
        let mut ib = inbox.borrow_mut();
        ib.queue_serial += 1;
        input.serial = ib.queue_serial;
        let follow: Vec<Queued> = ib.follow_up.drain(..).collect();
        ib.steer.extend(follow);
        ib.steer.push_back(input);
        ib.steer_notify.notify_one();
    }
    publish(inbox, events);
}

/// Consumes a submitted prompt as steering while an interruptible wait is active. `false` for any
/// other command, which keeps its usual handling.
pub(super) fn steer_now(c: Command, origin: Option<u64>, inbox: &SharedInbox, events: &EventTx) -> bool {
    let input = match c {
        Command::Prompt(i) | Command::Steer(i) | Command::FollowUp(i) => i,
        _ => return false,
    };
    steer_input(Queued { input, origin, serial: 0 }, inbox, events);
    true
}

/// Moves already-queued steering and follow-ups into steering, so a newly registered wait is
/// released by input that arrived before it. Returns whether there was any.
pub(super) fn promote_queued(inbox: &SharedInbox, events: &EventTx) -> bool {
    {
        let mut ib = inbox.borrow_mut();
        if ib.steer.is_empty() && ib.follow_up.is_empty() {
            return false;
        }
        let follow: Vec<Queued> = ib.follow_up.drain(..).collect();
        ib.steer.extend(follow);
        ib.steer_notify.notify_one();
    }
    publish(inbox, events);
    true
}

/// Sends the queue's current contents to the front end.
pub(super) fn publish(inbox: &SharedInbox, events: &EventTx) {
    let ib = inbox.borrow();
    let state = QueueState {
        steer: ib.steer.iter().map(|q| q.input.clone()).collect(),
        follow_up: ib.follow_up.iter().map(|q| q.input.clone()).collect(),
    };
    let _ = events.send(AgentEvent::Queue(state));
}

/// Queue and stop commands act on the inbox at once, mid-turn or between turns. Any other command is handed back.
pub(super) fn inbox_cmd(c: Command, origin: Option<u64>, inbox: &SharedInbox, events: &EventTx) -> Result<(), Command> {
    let steer = matches!(&c, Command::Steer(_));
    match c {
        Command::Steer(input) | Command::FollowUp(input) => {
            let mut ib = inbox.borrow_mut();
            ib.queue_serial += 1;
            let queued = Queued { input, origin, serial: ib.queue_serial };
            if steer {
                ib.steer.push_back(queued);
                ib.steer_notify.notify_one();
            } else {
                ib.follow_up.push_back(queued);
            }
        }
        Command::PopQueue => {
            let popped = {
                let mut ib = inbox.borrow_mut();
                ib.steer.pop_back().or_else(|| ib.follow_up.pop_back())
            };
            // To whoever asked, not to whoever queued it: popping takes the message over.
            if let Some(p) = popped {
                let _ = events.send(AgentEvent::QueuePopped(p.input).to_origin(origin));
            }
        }
        Command::TakeNewestQueued(id) => {
            let mut ib = inbox.borrow_mut();
            let newest = |lane: &std::collections::VecDeque<Queued>| {
                lane.iter().enumerate().map(|(index, q)| (q.serial, index)).max()
            };
            let s = newest(&ib.steer);
            let f = newest(&ib.follow_up);
            let (lane, point) = if s >= f { (&mut ib.steer, s) } else { (&mut ib.follow_up, f) };
            let input = point.and_then(|(_, index)| lane.remove(index)).map(|p| {
                let mut input = p.input;
                for image in &mut input.images {
                    let metadata = mu_base::image::metadata(image);
                    if !metadata.blob.is_empty() {
                        *image = metadata;
                    }
                }
                input
            });
            let _ = events.send(AgentEvent::QueueTaken { id, input }.to_origin(origin));
        }
        Command::Cancel | Command::Withdraw => {
            let mut ib = inbox.borrow_mut();
            if matches!(c, Command::Withdraw) {
                ib.withdraw = Some(origin);
            }
            ib.cancel.cancel();
            return Ok(());
        }
        Command::RestartRequest => {
            match &inbox.borrow().restart {
                Some(request) => request.cancel(),
                None => {
                    let _ = events.send(AgentEvent::Notice("no model request is in flight".into()).to_origin(origin));
                }
            }
            return Ok(());
        }
        Command::Stop => {
            inbox.borrow_mut().stop = true;
            return Ok(());
        }
        other => return Err(other),
    }
    publish(inbox, events);
    Ok(())
}

/// Hands what a finished turn did not take to the front end, after its `TurnEnd`; the front end
/// restores it to the composer. Each sender gets back only its own.
pub(super) fn report_dropped(inbox: &SharedInbox, events: &EventTx) {
    let queued = take_queue(inbox);
    if queued.is_empty() {
        return;
    }
    publish(inbox, events);
    let mut senders: Vec<(Option<u64>, Vec<UserInput>)> = Vec::new();
    for q in queued {
        match senders.iter_mut().find(|(origin, _)| *origin == q.origin) {
            Some((_, inputs)) => inputs.push(q.input),
            None => senders.push((q.origin, vec![q.input])),
        }
    }
    for (origin, inputs) in senders {
        let _ = events.send(AgentEvent::QueuedDropped(inputs).to_origin(origin));
    }
}
