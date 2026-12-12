use super::*;
use crate::views::reply::State;
use mu_front::reply::{ReplyPicker, ReplyResult};

impl SessionView {
    pub(super) fn open_reply(&mut self, at: Option<BlockId>, window: &mut Window, cx: &mut Context<Self>) {
        if self.request_docked() || self.reply.is_some() {
            return;
        }
        self.clear_pointer(cx);
        let replies = self.agent.replies();
        let picker = match at {
            None => ReplyPicker::open(replies),
            Some(id) => match self.agent.reply_index(id) {
                Some(index) => ReplyPicker::open_at(replies, Some(index)),
                None => self.agent.entries().iter().find(|e| e.id == id).and_then(|e| match &e.block {
                    Block::Prose { md, .. } => ReplyPicker::open(std::slice::from_ref(&md.src)),
                    _ => None,
                }),
            },
        };
        if let Some(picker) = picker {
            self.cursor = None;
            self.reply = Some(State::new(picker));
        } else {
            self.enter_cursor();
        }
        self.sync_focus(window, cx);
    }

    pub(super) fn reply_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &mut self.reply else { return };
        let result = s.picker.on_key(&key, &self.km, s.page(), &[]);
        self.reply_result(result, window, cx);
    }

    pub(crate) fn reply_action(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &mut self.reply else { return };
        let result = s.picker.run(name, s.page());
        self.reply_result(result, window, cx);
        self.settle(window, cx);
    }

    fn reply_result(&mut self, result: ReplyResult, window: &mut Window, cx: &mut Context<Self>) {
        match result {
            ReplyResult::Pending => {
                if let Some(s) = &mut self.reply {
                    s.reveal();
                }
            }
            ReplyResult::Close => self.reply = None,
            ReplyResult::Quote(quotes) => {
                self.reply = None;
                self.composer.update(cx, |c, cx| c.quote(&quotes, window, cx));
            }
        }
    }

    pub(crate) fn reply_click(&mut self, unit: usize, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.reply {
            s.picker.click(unit);
            cx.notify();
        }
    }

    pub(crate) fn reply_drag(&mut self, from: (usize, usize), to: (usize, usize), cx: &mut Context<Self>) {
        if let Some(s) = &mut self.reply {
            s.picker.drag(from, to);
            cx.notify();
        }
    }
}
