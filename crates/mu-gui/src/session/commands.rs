//! Argument-bearing slash commands shared with the setup panel.
use super::*;
use gpui::ClipboardItem;
use mu_front::commands::{CopyTarget, copied_text_notice, copy_target};

impl SessionView {
    /// Handles the argument forms before the ordinary slash-command match.
    pub(super) fn slash_arguments(&mut self, name: &str, arg: &str, cx: &mut Context<Self>) -> bool {
        if arg.is_empty()
            || !matches!(
                name,
                "theme" | "roles" | "modelset" | "copy" | "login" | "logout" | "dependencies" | "mcp" | "context"
            )
        {
            return false;
        }
        if name == "copy" {
            match copy_target(&self.agent, arg, self.is_remote()) {
                CopyTarget::Text(text) => {
                    let notice = copied_text_notice(&text);
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    self.notice(&notice);
                }
                CopyTarget::CreateLocalDir(dir) => self.copy_local(dir, cx),
                CopyTarget::Notice(why) => self.notice(why),
                CopyTarget::Usage(usage) => self.error(usage),
            }
        } else {
            cx.emit(SessionEvent::SetupCommand { name: name.to_string(), arg: arg.to_string() });
        }
        true
    }

    fn copy_local(&mut self, dir: String, cx: &mut Context<Self>) {
        let path = dir.clone();
        let create = guard::spawn(cx.background_executor(), move || {
            guard::blocking("creating the session's local directory");
            std::fs::create_dir_all(&path).map_err(|e| format!("cannot create {path}: {e}"))
        });
        cx.spawn(async move |this, cx| {
            let result = create.await;
            ux::gone::update(&this, cx, |this, cx| {
                match result {
                    Ok(()) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(dir.clone()));
                        this.notice(&format!("Copied {dir}"));
                    }
                    Err(e) => this.error(&e),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
