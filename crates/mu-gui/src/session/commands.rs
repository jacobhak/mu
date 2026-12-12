//! Argument-bearing slash commands shared with the setup panel.
use super::*;
use gpui::ClipboardItem;
use mu_front::text::markdown;

impl SessionView {
    /// Handles the argument forms before the ordinary slash-command match.
    pub(super) fn slash_arguments(&mut self, name: &str, arg: &str, cx: &mut Context<Self>) -> bool {
        if arg.is_empty()
            || !matches!(name, "theme" | "roles" | "modelset" | "copy" | "login" | "logout" | "mcp" | "context")
        {
            return false;
        }
        if matches!(name, "login" | "logout" | "mcp" | "roles")
            && self.agent.running
            && self.host_name != mu_common::host::name()
        {
            self.notice(mu_front::commands::BUSY);
            return true;
        }
        if name == "copy" {
            if arg == "local" {
                self.copy_local(cx);
                return true;
            }
            let text = match arg {
                "code" => {
                    self.agent.replies().iter().rev().find_map(|r| markdown::code_blocks(r).pop().map(|(_, b)| b))
                }
                "cmd" | "command" => self.agent.bash_cmds.last().cloned(),
                "link" | "url" => self.agent.replies().iter().rev().find_map(|r| markdown::links(r).pop()),
                _ => {
                    self.error("Usage: /copy [code|cmd|link|local]");
                    return true;
                }
            };
            if let Some(text) = text {
                let count = text.chars().count();
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.notice(&format!("Copied {}", ux::copy::count(count, "char", "chars")));
            } else {
                self.notice(match arg {
                    "code" => "No code block to copy.",
                    "cmd" | "command" => "No command to copy.",
                    _ => "No link to copy.",
                });
            }
        } else {
            cx.emit(SessionEvent::SetupCommand { name: name.to_string(), arg: arg.to_string() });
        }
        true
    }

    fn copy_local(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.agent.status.local_dir.clone() else {
            return self.notice("No session yet, so there is no session directory.");
        };
        if self.host_name != mu_common::host::name() {
            return self.notice("Cannot create the session directory on a remote host.");
        }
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
