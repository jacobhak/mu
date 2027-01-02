use super::*;

impl Agent {
    pub(super) fn apply_title(&mut self, t: String, source: TitleSource) {
        if let Some(s) = self.session.as_mut() {
            s.set_title(&t, source);
        }
        self.title.text = Some(t);
        self.emit_status();
    }
}
