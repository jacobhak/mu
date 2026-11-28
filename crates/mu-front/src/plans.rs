//! The files a host offers its UI for editing (a plan under review, a memory file). A host answers
//! `read_file` and `write_file` only for a path it handed out itself on this connection, so the UI
//! cannot use those calls to reach any other file.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct HandedOut(RefCell<HashSet<PathBuf>>);

impl HandedOut {
    /// Records a path the host sent to the UI, so that it answers for it.
    pub fn hand_out(&self, path: &Path) {
        self.0.borrow_mut().insert(path.to_path_buf());
    }

    pub fn check(&self, path: &Path) -> Result<(), String> {
        if self.0.borrow().contains(path) {
            Ok(())
        } else {
            Err(format!("{} is not a file the host offered for editing", path.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_handed_out_path_passes_and_each_list_is_its_own() {
        let (a, b) = (HandedOut::default(), HandedOut::default());
        a.hand_out(Path::new("/p/plan.md"));
        assert!(a.check(Path::new("/p/plan.md")).is_ok());
        assert!(a.check(Path::new("/p/other.md")).unwrap_err().contains("not a file the host offered"));
        assert!(b.check(Path::new("/p/plan.md")).is_err(), "another connection's list does not carry over");
    }
}
