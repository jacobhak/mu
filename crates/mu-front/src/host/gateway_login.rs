//! Signing in to the providers a gateway plugin serves (omp's or pi's). The plugin names the program; the
//! agent's host runs it in a hidden pty, reads its output with `Recognizer` and pushes the steps to the
//! connection that asked. Answers and cancel come back as host calls. When the program exits the host
//! seals what it wrote and pushes the result.

use mu_base::pty::Cleaner;
use mu_common::secret::Secret;
use serde::{Deserialize, Serialize};
#[cfg(feature = "local-host")]
use std::path::Path;
#[cfg(feature = "local-host")]
use tokio::sync::{mpsc::UnboundedReceiver, oneshot};

pub const GATEWAY_LOGINS: &str = "gateway_logins";
/// `Option<provider>` -> `()`: starts the program; its steps are pushed as `GATEWAY_STEP`.
pub const GATEWAY_LOGIN: &str = "gateway_login";
/// `Input` -> `()`: the answer to the prompt the program asked.
pub const GATEWAY_LOGIN_INPUT: &str = "gateway_login_input";
/// `()` -> `()`: stops the program; what it wrote is sealed when it exits.
pub const GATEWAY_LOGIN_CANCEL: &str = "gateway_login_cancel";
/// Pushed: one `GatewayStep` of a running sign-in.
pub const GATEWAY_STEP: &str = "gateway_login_step";

/// A provider the gateway plugin signs in to; without an `id`, the plugin's tool asks which.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoginRow {
    pub id: Option<String>,
    pub label: String,
}

#[derive(Serialize, Deserialize)]
pub struct Input {
    pub text: Secret,
}

/// What a running sign-in shows: a link to open, a question, a line of status, or the end.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum GatewayStep {
    Url(String),
    /// A question the program waits on. `secret` is true for a key, which the screen masks.
    Prompt {
        label: String,
        secret: bool,
    },
    Notice(String),
    Done(Result<(), String>),
}

/// Reads the program's output into steps (the gateway sign-in's prompt table).
/// A line the table does not match is a notice, so a change in the program degrades the screen only.
#[derive(Default)]
pub struct Recognizer {
    cleaner: Cleaner,
    /// The open line was already sent as a prompt.
    asked: bool,
    /// The answer last typed: the terminal echoes it back as the next line.
    echo: Option<String>,
    awaiting_url: bool,
    failure: Option<String>,
}

impl Recognizer {
    /// The output so far: its complete lines. The open line is not looked at yet, because a read can end
    /// before the newline of a line that is not a prompt (`idle` decides).
    pub fn feed(&mut self, raw: &str) -> Vec<GatewayStep> {
        let mut steps = Vec::new();
        for line in self.cleaner.push(raw).lines() {
            if std::mem::take(&mut self.asked) {
                continue;
            }
            steps.extend(self.line(line));
        }
        steps
    }

    /// Whether the open line is a prompt not yet asked: it ends in `:` (omp writes a prompt without a
    /// newline and waits).
    pub fn pending(&self) -> bool {
        !self.asked && prompt(self.cleaner.partial()).is_some()
    }

    /// The output has been quiet: an open line that still ends in `:` is a prompt, since a line that was
    /// only split by a read would have been completed by now.
    pub fn idle(&mut self) -> Vec<GatewayStep> {
        let Some(step) = self.pending().then(|| prompt(self.cleaner.partial())).flatten() else {
            return Vec::new();
        };
        self.asked = true;
        vec![step]
    }

    /// The output ended: what the open line says.
    pub fn finish(&mut self) -> Vec<GatewayStep> {
        let line = self.cleaner.finish();
        if std::mem::take(&mut self.asked) {
            return Vec::new();
        }
        self.line(&line)
    }

    /// An answer was written to the program; its echo is not output to show.
    pub fn answered(&mut self, text: &str) {
        self.echo = Some(text.trim().to_string());
    }

    /// The failure the program reported, if it did (`Login failed: …`, `No credentials were stored`).
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    fn line(&mut self, line: &str) -> Vec<GatewayStep> {
        let text = line.trim();
        if self.echo.take().is_some_and(|echo| echo == text) || text.is_empty() {
            return Vec::new();
        }
        if self.awaiting_url && (text.starts_with("https://") || text.starts_with("http://")) {
            self.awaiting_url = false;
            return vec![GatewayStep::Url(text.to_string())];
        }
        if text.starts_with("Open this URL in your browser:") {
            self.awaiting_url = true;
        }
        if text.starts_with("Login failed:") || text.starts_with("No credentials were stored") {
            self.failure = Some(text.to_string());
        }
        vec![GatewayStep::Notice(text.to_string())]
    }
}

/// The question an open line asks, if it asks one: the text ends in `:` (omp's prompts, `oauth-terminal.ts`).
fn prompt(text: &str) -> Option<GatewayStep> {
    let label = text.trim_end();
    if !label.ends_with(':') || label.len() < 2 {
        return None;
    }
    // The paste, the yes/no risk warning and the provider number are typed answers, not keys.
    let plain =
        label.contains("authorization code") || label.contains("accept the risk") || label.contains("Enter number");
    Some(GatewayStep::Prompt { label: label.to_string(), secret: !plain })
}

/// Runs `argv` in a hidden pty in `cwd` with `env` added, and reports its steps through `push`. Lines
/// from `input` are its answers; a message on `cancel` (or dropping its sender) kills it. Returns how the
/// sign-in went, before the plugin seals what it wrote.
#[cfg(feature = "local-host")]
pub async fn drive(
    argv: &[String],
    env: &[(String, String)],
    cwd: &Path,
    mut input: UnboundedReceiver<String>,
    mut cancel: oneshot::Receiver<()>,
    mut push: impl FnMut(GatewayStep),
) -> Result<(), String> {
    use mu_common::text::sh_quote;
    use std::time::Duration;

    // How long an open line ending in `:` stays quiet before it is taken for a question.
    const PROMPT_IDLE: Duration = Duration::from_millis(100);
    if argv.is_empty() {
        return Err("the gateway plugin named no program".into());
    }
    let command = argv.iter().map(|a| sh_quote(a)).collect::<Vec<_>>().join(" ");
    let env: Vec<(&str, String)> = env.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    let pty = mu_base::pty::spawn(&command, cwd, 120, 40, &env).map_err(|e| format!("cannot run the sign-in: {e}"))?;
    let (io, mut child) = (pty.io.clone(), pty.child);
    let mut rec = Recognizer::default();
    let mut buf = [0u8; 4096];
    let (mut eof, mut killed) = (false, false);
    let status = loop {
        tokio::select! {
            read = io.read(&mut buf), if !eof => match read {
                Ok(n) if n > 0 => {
                    for step in rec.feed(&String::from_utf8_lossy(&buf[..n])) {
                        push(step);
                    }
                }
                _ => eof = true,
            },
            _ = tokio::time::sleep(PROMPT_IDLE), if rec.pending() => {
                for step in rec.idle() {
                    push(step);
                }
            }
            Some(text) = input.recv() => {
                rec.answered(&text);
                let mut bytes = format!("{text}\r").into_bytes();
                while !bytes.is_empty() {
                    match io.write_some(&bytes).await {
                        Ok(n) => {
                            bytes.drain(..n);
                        }
                        Err(_) => break,
                    }
                }
            }
            _ = &mut cancel, if !killed => {
                killed = true;
                io.signal(libc::SIGKILL);
            }
            status = child.wait() => break status,
        }
    };
    // What the program wrote before it exited is still read: the last lines carry the result.
    while let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(200), io.read(&mut buf)).await {
        if n == 0 {
            break;
        }
        for step in rec.feed(&String::from_utf8_lossy(&buf[..n])) {
            push(step);
        }
    }
    for step in rec.finish() {
        push(step);
    }
    if killed {
        return Err("the sign-in was cancelled".into());
    }
    match status {
        Ok(s) if s.success() => match rec.failure() {
            Some(why) => Err(why.to_string()),
            None => Ok(()),
        },
        Ok(s) => Err(rec.failure().map_or_else(|| format!("the sign-in exited with {s}"), str::to_string)),
        Err(e) => Err(format!("cannot run the sign-in: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The chunks as reads, with the output quiet after each: what a program that waits shows.
    fn feed_all(chunks: &[&str]) -> Vec<GatewayStep> {
        let mut rec = Recognizer::default();
        let mut steps = Vec::new();
        for c in chunks {
            steps.extend(rec.feed(c));
            steps.extend(rec.idle());
        }
        steps.extend(rec.finish());
        steps
    }

    #[test]
    fn a_read_that_ends_before_the_newline_does_not_make_a_prompt() {
        let mut rec = Recognizer::default();
        let mut steps = rec.feed("Open this URL in your browser:");
        assert!(steps.is_empty() && rec.pending(), "{steps:?}");
        steps.extend(rec.feed("\r\nhttps://auth.example/a\r\n"));
        steps.extend(rec.idle());
        steps.extend(rec.finish());
        assert_eq!(
            steps,
            [notice("Open this URL in your browser:"), GatewayStep::Url("https://auth.example/a".into())]
        );
    }

    #[test]
    fn an_answer_is_not_shown_when_the_terminal_echoes_it() {
        let mut rec = Recognizer::default();
        assert!(rec.feed("Enter your API key: ").is_empty());
        assert_eq!(rec.idle(), [prompt_of("Enter your API key:", true)]);
        rec.answered("sk-1");
        assert!(rec.feed("sk-1\r\n").is_empty());
        assert_eq!(rec.feed("Saved\n"), [notice("Saved")]);
    }

    fn notice(s: &str) -> GatewayStep {
        GatewayStep::Notice(s.into())
    }

    fn prompt_of(label: &str, secret: bool) -> GatewayStep {
        GatewayStep::Prompt { label: label.into(), secret }
    }

    #[test]
    fn a_link_is_the_line_after_the_open_url_line() {
        let steps = feed_all(&["Open this URL in your browser:\r\n", "https://auth.example/x?y=1\r\n"]);
        assert_eq!(
            steps,
            [notice("Open this URL in your browser:"), GatewayStep::Url("https://auth.example/x?y=1".into())]
        );
    }

    #[test]
    fn the_local_shortcut_and_instructions_are_notices_after_the_link() {
        let steps = feed_all(&[
            "Open this URL in your browser:\nhttps://a.example/\nLocal shortcut (this machine only): http://localhost/\n",
        ]);
        assert_eq!(steps[1], GatewayStep::Url("https://a.example/".into()));
        assert_eq!(steps[2], notice("Local shortcut (this machine only): http://localhost/"));
    }

    #[test]
    fn a_paste_prompt_is_a_plain_prompt_even_when_split() {
        let steps = feed_all(&["Paste the authorization code (or full redirect ", "URL): "]);
        assert_eq!(steps, [prompt_of("Paste the authorization code (or full redirect URL):", false)]);
    }

    #[test]
    fn a_key_prompt_is_secret() {
        let steps = feed_all(&["Enter your API key: "]);
        assert_eq!(steps, [prompt_of("Enter your API key:", true)]);
    }

    #[test]
    fn a_prompt_is_asked_once_however_many_chunks_it_comes_in() {
        let steps = feed_all(&["Enter your ", "API key: ", "\n"]);
        assert_eq!(steps, [prompt_of("Enter your API key:", true)]);
    }

    #[test]
    fn the_risk_warning_and_the_provider_number_are_plain_prompts() {
        let steps = feed_all(&["Type \"yes\" to accept the risk and continue (yes): "]);
        assert_eq!(steps, [prompt_of("Type \"yes\" to accept the risk and continue (yes):", false)]);
        let steps = feed_all(&["Enter number (1-2): "]);
        assert_eq!(steps, [prompt_of("Enter number (1-2):", false)]);
    }

    #[test]
    fn the_provider_list_and_the_waiting_line_are_notices() {
        let steps =
            feed_all(&["Select a provider:\n  1. Claude\n  2. Other\n", "Waiting for device authorization...\n"]);
        assert_eq!(steps.len(), 4, "{steps:?}");
        assert_eq!(steps[0], notice("Select a provider:"));
        assert_eq!(steps[1], notice("1. Claude"));
        assert_eq!(steps[3], notice("Waiting for device authorization..."));
    }

    #[test]
    fn a_failure_is_remembered_and_shown() {
        let mut rec = Recognizer::default();
        let steps = rec.feed("Login failed: bad code\n");
        assert_eq!(steps, [notice("Login failed: bad code")]);
        assert_eq!(rec.failure(), Some("Login failed: bad code"));
        let steps = feed_all(&["Logged in to Claude\n"]);
        assert_eq!(steps, [notice("Logged in to Claude")]);
    }

    #[test]
    fn a_line_that_ends_without_a_colon_is_not_a_prompt_until_it_does() {
        let mut rec = Recognizer::default();
        assert!(rec.feed("Check the code").is_empty() && rec.idle().is_empty());
        assert!(rec.feed(": ").is_empty());
        assert_eq!(rec.idle(), [prompt_of("Check the code:", true)]);
    }

    #[test]
    fn steps_survive_the_wire() {
        for s in [
            GatewayStep::Url("https://x/".into()),
            GatewayStep::Prompt { label: "Key:".into(), secret: true },
            GatewayStep::Notice("n".into()),
            GatewayStep::Done(Err("no".into())),
        ] {
            let back: GatewayStep = serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
            assert_eq!(back, s);
        }
        let r = LoginRow { id: None, label: "Other".into() };
        let back: LoginRow = serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        assert_eq!(back, r);
    }

    #[test]
    fn an_input_is_read_back_and_its_debug_hides_it() {
        let input: Input = serde_json::from_value(serde_json::json!({"text": "sk-123"})).unwrap();
        assert_eq!(input.text.expose(), "sk-123");
        assert!(!format!("{:?}", input.text).contains("sk-123"));
    }

    #[cfg(feature = "local-host")]
    fn sh(script: &str) -> Vec<String> {
        vec!["sh".into(), "-c".into(), script.into()]
    }

    /// Runs a fake program that asks for a code and then logs in with it.
    #[cfg(feature = "local-host")]
    #[tokio::test(flavor = "current_thread")]
    async fn a_program_is_driven_through_its_pty_and_answered() {
        let dir = std::env::temp_dir();
        let script = "echo 'Open this URL in your browser:'; echo https://auth.example/a; \
                      printf 'Paste the authorization code (or full redirect URL): '; read code; \
                      echo \"Logged in to $code\"";
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut steps = Vec::new();
        let (_cancel, cancelled) = oneshot::channel();
        // The answer goes in once the program asks, as a user's would.
        let r = drive(&sh(script), &[], &dir, rx, cancelled, |s| {
            if matches!(s, GatewayStep::Prompt { .. }) {
                let _ = tx.send("abc".into());
            }
            steps.push(s);
        })
        .await;
        assert_eq!(r, Ok(()), "{steps:?}");
        assert!(steps.contains(&GatewayStep::Url("https://auth.example/a".into())), "{steps:?}");
        assert!(steps.contains(&prompt_of("Paste the authorization code (or full redirect URL):", false)), "{steps:?}");
        assert!(steps.contains(&notice("Logged in to abc")), "{steps:?}");
    }

    #[cfg(feature = "local-host")]
    #[tokio::test(flavor = "current_thread")]
    async fn a_failing_program_says_why() {
        let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let script = "echo 'Login failed: nope'; exit 1";
        let (_cancel, cancelled) = oneshot::channel();
        let r = drive(&sh(script), &[], &std::env::temp_dir(), rx, cancelled, |_| {}).await;
        assert_eq!(r, Err("Login failed: nope".into()));
    }

    #[cfg(feature = "local-host")]
    #[tokio::test(flavor = "current_thread")]
    async fn cancelling_stops_the_program_and_says_so() {
        let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (cancel, cancelled) = oneshot::channel();
        cancel.send(()).unwrap();
        let r = drive(&sh("sleep 30"), &[], &std::env::temp_dir(), rx, cancelled, |_| {}).await;
        assert_eq!(r, Err("the sign-in was cancelled".into()));
    }

    #[cfg(feature = "local-host")]
    #[tokio::test(flavor = "current_thread")]
    async fn a_program_that_is_not_there_is_reported() {
        let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (_cancel, cancelled) = oneshot::channel();
        let r = drive(&[], &[], &std::env::temp_dir(), rx, cancelled, |_| {}).await;
        assert_eq!(r, Err("the gateway plugin named no program".into()));
    }
}
