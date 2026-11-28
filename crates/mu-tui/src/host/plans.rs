//! Reading and writing the host files the UI edits: a plan under review, a memory file (table rows
//! "Plan review, /plans" and the file part of "/memory"). The host answers only for a path it handed
//! out itself this session (a `memory/files` reply, a plan-review event): the UI cannot use these calls
//! to reach any other file.

use super::local::{Local, Registry};
use super::{Answer, ready};
use std::rc::Rc;

pub use mu_front::host::plans::{READ_FILE, ReadFile, WRITE_FILE, WriteFile};

pub(super) fn register(r: &mut Registry) {
    r.add(READ_FILE, read_file);
    r.add(WRITE_FILE, write_file);
}

fn read_file(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: ReadFile| {
        l.handed_out.check(&a.path)?;
        match std::fs::read_to_string(&a.path) {
            Err(e) if a.missing_ok && e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            r => r.map_err(|e| e.to_string()),
        }
    })
}

fn write_file(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: WriteFile| {
        l.handed_out.check(&a.path)?;
        std::fs::write(&a.path, a.text).map_err(|e| e.to_string())
    })
}
