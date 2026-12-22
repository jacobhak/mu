//! An in-memory schedule for one sample agent. Sample prompts never fire.

use std::time::Instant;

use mu_base::events::wait_text;
use mu_front::host::schedule::{CALL, Request, Row, Status, WIRE, validate};
use serde_json::Value;

#[derive(Default)]
pub(super) struct Schedule {
    rows: Vec<Row>,
}

impl Schedule {
    pub(super) fn call(&mut self, name: &str, args: &Value, control: bool) -> Option<Result<Value, String>> {
        (name == CALL).then(|| {
            let req = Request::from_call(args.clone(), WIRE, control)?;
            self.apply(req)?;
            Ok(mu_front::host::encode(&self.rows))
        })
    }

    fn apply(&mut self, request: Request) -> Result<(), String> {
        let row = |id, delay: String, prompt: String, status| {
            let duration = validate(&delay, &prompt)?;
            Instant::now().checked_add(duration).ok_or("The delay is too long")?;
            Ok::<_, String>(Row { id, prompt, delay: delay.trim().into(), remaining: wait_text(duration), status })
        };
        let position = |id: &str| self.rows.iter().position(|r| r.id == id).ok_or("That prompt is no longer scheduled");
        match request {
            Request::List {} => {}
            Request::Create { delay, prompt } => {
                let id = uuid::Uuid::new_v4().to_string();
                self.rows.push(row(id, delay, prompt, Status::Scheduled)?);
            }
            Request::Edit { id, delay, prompt } => {
                let at = position(&id)?;
                self.rows[at] = row(id, delay, prompt, self.rows[at].status)?;
            }
            Request::SetPaused { id, paused } => {
                let at = position(&id)?;
                self.rows[at].status = if paused { Status::Paused } else { Status::Scheduled };
            }
            Request::Remove { id } => {
                let at = position(&id)?;
                self.rows.remove(at);
            }
        }
        Ok(())
    }
}
