//! SSH exec channels for agent discovery and attachment, over one authenticated transport per [`Connection`].

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use russh::client::{self, Handle, Msg};
use russh::keys::{Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, ChannelStream};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// A channel open takes one round trip. Allow extra time on links where even the login took seconds.
const MIN_REUSE_TIMEOUT: Duration = Duration::from_millis(200);
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const LIST_MAX_BYTES: usize = 1 << 20;
const STDERR_KEEP: usize = 512;

/// An ephemeral ed25519 client key. It lives in memory only and is never written out.
pub struct Identity {
    key: Arc<PrivateKey>,
    #[cfg(any(test, feature = "demo"))]
    pub(crate) sample: Option<crate::demo::Sample>,
}

impl Identity {
    /// The identity belongs to the in-memory sample workspace.
    pub(crate) fn is_sample(&self) -> bool {
        #[cfg(any(test, feature = "demo"))]
        return self.sample.is_some();
        #[cfg(not(any(test, feature = "demo")))]
        false
    }

    pub fn generate() -> Result<Self> {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).context("generate ed25519 key")?;
        Ok(Self::from_key(key))
    }

    pub fn from_key(key: PrivateKey) -> Self {
        Self {
            key: Arc::new(key),
            #[cfg(any(test, feature = "demo"))]
            sample: None,
        }
    }

    pub fn key(&self) -> &PrivateKey {
        &self.key
    }

    /// The public half in OpenSSH `authorized_keys` format.
    pub fn public_key(&self) -> Result<String> {
        self.key.public_key().to_openssh().context("encode public key")
    }

    /// Connects and authenticates as `user`. `pin` is the host key fingerprint, `SHA256:<base64>`; any other key is
    /// refused before authentication.
    async fn login(&self, host: &str, port: u16, user: &str, pin: &str) -> Result<Handle<Pinned>> {
        let pin = pin.trim();
        if !pin.starts_with("SHA256:") {
            bail!("host key pin must be a SHA256:… fingerprint");
        }
        let seen = Arc::new(Mutex::new(None));
        let handler = Pinned { pin: pin.to_owned(), seen: seen.clone() };
        let config = Arc::new(client::Config {
            inactivity_timeout: None,
            keepalive_interval: Some(Duration::from_secs(15)),
            keepalive_max: 3,
            nodelay: true,
            ..Default::default()
        });
        let key = PrivateKeyWithHashAlg::new(self.key.clone(), None);
        let attempt = async {
            let connect = |config, handler| client::connect(config, (host, port), handler);
            #[cfg(any(test, feature = "demo"))]
            let mut handle = match &self.sample {
                Some(sample) => client::connect_stream(config, sample.stream(), handler).await?,
                None => connect(config, handler).await?,
            };
            #[cfg(not(any(test, feature = "demo")))]
            let mut handle = connect(config, handler).await?;
            // We have just one identity. Sign immediately instead of probing the same key first.
            let auth = handle.authenticate_publickey_direct(user, key).await?;
            anyhow::ensure!(auth.success(), "the server refused the key for user {user}");
            Ok::<_, anyhow::Error>(handle)
        };
        let outcome = tokio::time::timeout(CONNECT_TIMEOUT, attempt)
            .await
            .map_err(|_| anyhow::anyhow!("connecting to {host}:{port} timed out"))?;
        match outcome {
            Ok(handle) => Ok(handle),
            Err(e) => {
                let presented = seen.lock().ok().and_then(|s| s.clone());
                match presented {
                    Some(fp) if fp != pin => {
                        bail!("host key mismatch: expected {pin}, the server presented {fp}")
                    }
                    _ => Err(anyhow::anyhow!("connect to {host}:{port}: {e:#}")),
                }
            }
        }
    }
}

struct Pinned {
    pin: String,
    seen: Arc<Mutex<Option<String>>>,
}

impl client::Handler for Pinned {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false);
        };
        let fp = key.fingerprint(HashAlg::Sha256).to_string();
        let ok = fp == self.pin;
        if let Ok(mut s) = self.seen.lock() {
            *s = Some(fp);
        }
        Ok(ok)
    }
}

/// One host login, made on first use and shared by every clone. A transport that has closed, or no longer opens
/// channels, is replaced by a new login; a command that was sent is never sent again.
#[derive(Clone)]
pub struct Connection {
    shared: Arc<Shared>,
}

struct Shared {
    identity: Arc<Identity>,
    host: String,
    port: u16,
    user: String,
    pin: String,
    transport: tokio::sync::Mutex<Transport>,
}

#[derive(Default)]
struct Transport {
    handle: Option<Arc<Handle<Pinned>>>,
    reuse_timeout: Duration,
    /// The last failed login, handed to the callers that were already waiting for it.
    failed: Option<(Instant, String)>,
}

/// A session channel that is closed when dropped, which russh's `Channel` does not do.
struct SessionChannel(Option<Channel<Msg>>);

impl Drop for SessionChannel {
    fn drop(&mut self) {
        if let (Some(channel), Ok(runtime)) = (self.0.take(), tokio::runtime::Handle::try_current()) {
            runtime.spawn(async move {
                let _ = channel.close().await;
            });
        }
    }
}

/// Opens a channel within `limit`. The open runs on its own task, so one confirmed after the caller gave up is
/// closed rather than left counting against the server's session limit.
async fn open_within(handle: &Arc<Handle<Pinned>>, limit: Duration) -> Result<SessionChannel> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = handle.clone();
    tokio::spawn(async move {
        let _ = tx.send(handle.channel_open_session().await.map(|channel| SessionChannel(Some(channel))));
    });
    let opened = tokio::time::timeout(limit, rx).await.context("open channel: timed out")?;
    opened.context("open channel")?.context("open channel")
}

impl Connection {
    /// `(host, port, user)` as the user configured them.
    pub(crate) fn endpoint(&self) -> (&str, u16, &str) {
        let s = &*self.shared;
        (&s.host, s.port, &s.user)
    }

    pub fn new(identity: Arc<Identity>, host: String, port: u16, user: String, pin: String) -> Self {
        let transport = tokio::sync::Mutex::default();
        Self { shared: Arc::new(Shared { identity, host, port, user, pin, transport }) }
    }

    /// Concurrent requests replace the same dead transport only once.
    async fn transport(
        &self,
        replace: Option<&Arc<Handle<Pinned>>>,
    ) -> Result<(Arc<Handle<Pinned>>, Option<Duration>)> {
        let asked = Instant::now();
        let s = &*self.shared;
        let mut transport = s.transport.lock().await;
        if let Some(handle) = &transport.handle
            && !handle.is_closed()
            && !replace.is_some_and(|old| Arc::ptr_eq(old, handle))
        {
            return Ok((handle.clone(), Some(transport.reuse_timeout)));
        }
        transport.handle = None;
        if let Some((_, error)) = transport.failed.as_ref().filter(|(at, _)| *at >= asked) {
            bail!("{error}");
        }
        let start = Instant::now();
        match s.identity.login(&s.host, s.port, &s.user, &s.pin).await {
            Ok(handle) => {
                #[cfg(any(test, feature = "demo"))]
                if std::env::var_os("MU_SMOKE_TIMINGS").is_some() {
                    eprintln!("MU_TIMING SSH login: {} ms", start.elapsed().as_millis());
                }
                let handle = Arc::new(handle);
                transport.handle = Some(handle.clone());
                transport.reuse_timeout = (start.elapsed() / 2).clamp(MIN_REUSE_TIMEOUT, Duration::from_secs(2));
                transport.failed = None;
                Ok((handle, None))
            }
            Err(e) => {
                transport.failed = Some((Instant::now(), format!("{e:#}")));
                Err(e)
            }
        }
    }

    /// A new session channel and the transport carrying it. A reused transport that is gone, silent or refuses the
    /// channel (`MaxSessions`) is replaced; streams already on it keep it.
    async fn open(&self) -> Result<(SessionChannel, Arc<Handle<Pinned>>)> {
        let (handle, reuse) = self.transport(None).await?;
        match open_within(&handle, reuse.unwrap_or(CONNECT_TIMEOUT)).await {
            Ok(channel) => Ok((channel, handle)),
            Err(e) if reuse.is_none() => Err(e),
            Err(_) => {
                let (replacement, _) = self.transport(Some(&handle)).await?;
                Ok((open_within(&replacement, CONNECT_TIMEOUT).await?, replacement))
            }
        }
    }

    pub async fn list(&self, profile: &str) -> Result<crate::lifecycle::Overview> {
        let command = list_command(profile)?;
        #[cfg(any(test, feature = "demo"))]
        let start = Instant::now();
        let out = tokio::time::timeout(LIST_TIMEOUT, self.run(&command))
            .await
            .map_err(|_| anyhow::anyhow!("listing agents timed out"))??;
        #[cfg(any(test, feature = "demo"))]
        if std::env::var_os("MU_SMOKE_TIMINGS").is_some() {
            eprintln!("MU_TIMING list including any login: {} ms", start.elapsed().as_millis());
        }
        let text = std::str::from_utf8(&out).context("agent list is not UTF-8")?;
        crate::lifecycle::parse_agents(text)
    }

    /// The protocol stream of `mu host --stdio`, started in `cwd` when given (`~` and `~/…` expand on the host).
    pub async fn host_stream(
        &self,
        profile: &str,
        cwd: Option<&str>,
    ) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + 'static> {
        self.stream(host_command(profile, cwd)?, None).await
    }

    /// The protocol stream of a command: its stdout is read, what is written goes to its stdin, and stderr is
    /// dropped. Reads end when the command closes its stdout.
    pub(crate) async fn command_stream(
        &self,
        command: &str,
    ) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + 'static> {
        self.stream(command.to_owned(), None).await
    }

    pub(crate) async fn stream(&self, command: String, hello: Option<Vec<u8>>) -> Result<AttachStream> {
        let (mut session, handle) = self.open().await?;
        let channel = session.0.as_mut().context("open channel")?;
        channel.exec(true, command).await.context("start command")?;
        // Queue the protocol hello behind exec, but still require success before handing out the stream.
        if let Some(hello) = hello {
            channel.data(hello.as_slice()).await.context("write agent hello")?;
        }
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => break,
                Some(ChannelMsg::Failure) => bail!("the server refused to run the command"),
                Some(_) => {}
                None => bail!("the connection closed before the command started"),
            }
        }
        let channel = session.0.take().context("open channel")?;
        Ok(AttachStream { inner: channel.into_stream(), _conn: handle })
    }

    /// Runs `command`, returning its stdout; a non-zero exit is an error carrying the start of stderr.
    pub(crate) async fn run(&self, command: &str) -> Result<Vec<u8>> {
        self.run_with_input(command, None).await
    }

    /// Keeps stdout even on a failed exit, for commands that report partial results there.
    pub(crate) async fn run_status(&self, command: &str) -> Result<CommandOutput> {
        self.run_status_with_input(command, None).await
    }

    /// `run` with `input` written to the command's stdin, then end of input. The input never appears in the command
    /// line.
    pub(crate) async fn run_with_input(&self, command: &str, input: Option<&[u8]>) -> Result<Vec<u8>> {
        let out = self.run_status_with_input(command, input).await?;
        out.exit_result()?;
        Ok(out.stdout)
    }

    async fn run_status_with_input(&self, command: &str, input: Option<&[u8]>) -> Result<CommandOutput> {
        let (mut session, _handle) = self.open().await?;
        let channel = session.0.as_mut().context("open channel")?;
        channel.exec(true, command).await.context("start command")?;
        if let Some(input) = input {
            channel.data(input).await.context("write command input")?;
            channel.eof().await.context("end command input")?;
        }
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut status = None;
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => {
                    if out.len() + data.len() > LIST_MAX_BYTES {
                        bail!("command output is larger than {LIST_MAX_BYTES} bytes");
                    }
                    out.extend_from_slice(&data);
                }
                ChannelMsg::ExtendedData { data, .. } => {
                    let room = STDERR_KEEP.saturating_sub(err.len());
                    err.extend_from_slice(&data[..data.len().min(room)]);
                }
                ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                ChannelMsg::Failure => bail!("the server refused to run the command"),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok(CommandOutput { stdout: out, status, stderr: err })
    }
}

pub(crate) struct CommandOutput {
    pub stdout: Vec<u8>,
    pub status: Option<u32>,
    stderr: Vec<u8>,
}

impl CommandOutput {
    pub fn exit_result(&self) -> Result<()> {
        match self.status {
            Some(0) => Ok(()),
            Some(n) => match String::from_utf8_lossy(&self.stderr).trim() {
                "" => bail!("mu exited with status {n}"),
                err => bail!("mu exited with status {n}: {err}"),
            },
            None => bail!("the command ended without an exit status"),
        }
    }
}

pub(crate) struct AttachStream {
    inner: ChannelStream<Msg>,
    _conn: Arc<Handle<Pinned>>,
}

impl AsyncRead for AttachStream {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for AttachStream {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn check_profile(profile: &str) -> Result<()> {
    if profile.starts_with('-') || profile.chars().any(char::is_control) {
        bail!("invalid profile name");
    }
    Ok(())
}

pub(crate) fn check_id(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && !id.starts_with('-')
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !ok {
        bail!("invalid agent id");
    }
    Ok(())
}

pub(crate) fn mu(profile: &str) -> Result<String> {
    check_profile(profile)?;
    Ok(if profile.is_empty() { "mu".to_owned() } else { format!("mu --profile {}", quote(profile)) })
}

pub(crate) fn list_command(profile: &str) -> Result<String> {
    Ok(format!("env MU_MOBILE_ACTIVITY=1 MU_MOBILE_PRS=1 {} agent list --json --mobile", mu(profile)?))
}

pub(crate) fn attach_command(profile: &str, id: &str) -> Result<String> {
    check_id(id)?;
    Ok(format!("{} attach --stdio {}", mu(profile)?, quote(id)))
}

/// A path or argument value that is safe to quote: nonempty, no control characters, and (for flag values) no
/// leading `-`.
fn check_text(what: &str, s: &str, flag_value: bool) -> Result<()> {
    if s.is_empty() || s.chars().any(char::is_control) || (flag_value && s.starts_with('-')) {
        bail!("invalid {what}");
    }
    Ok(())
}

/// `cd` target; a leading `~` or `~/` is left for the host's shell to expand, the rest is quoted.
fn cd(dir: &str) -> Result<String> {
    check_text("directory", dir, false)?;
    Ok(match dir {
        "~" => "cd ~".to_owned(),
        _ => match dir.strip_prefix("~/") {
            Some("") => "cd ~".to_owned(),
            Some(rest) => format!("cd ~/{}", quote(rest)),
            None => format!("cd -- {}", quote(dir)),
        },
    })
}

fn in_dir(cwd: Option<&str>, command: String) -> Result<String> {
    Ok(match cwd {
        Some(dir) => format!("{} && {command}", cd(dir)?),
        None => command,
    })
}

pub(crate) fn host_command(profile: &str, cwd: Option<&str>) -> Result<String> {
    in_dir(cwd, format!("{} host --stdio", mu(profile)?))
}

/// Start or resume in `cwd`; the host returns the id and resolved directory.
pub(crate) fn start_command(profile: &str, cwd: &str, resume: Option<&str>) -> Result<String> {
    let mut command = format!("{} agent --detach --mobile --owner ios", mu(profile)?);
    if let Some(resume) = resume {
        check_text("session", resume, true)?;
        command.push_str(&format!(" --resume {}", quote(resume)));
    }
    in_dir(Some(cwd), command)
}

/// `mu push`: the one-shot push-enrollment command, which reads one JSON line on stdin.
pub(crate) fn push_command(profile: &str) -> Result<String> {
    Ok(format!("{} push", mu(profile)?))
}

/// `mu agent stop|cancel ID`.
pub(crate) fn agent_command(profile: &str, verb: &str, id: &str) -> Result<String> {
    anyhow::ensure!(matches!(verb, "stop" | "cancel"), "unsupported agent command");
    check_id(id)?;
    Ok(format!("{} agent {verb} {}", mu(profile)?, quote(id)))
}

/// `mu agent restart ID --json`, waiting at most `wait` seconds for a busy turn.
pub(crate) fn restart_command(profile: &str, id: &str, wait: u32) -> Result<String> {
    check_id(id)?;
    Ok(format!("{} agent restart {} --json --wait {wait}", mu(profile)?, quote(id)))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::MobileClient;
    use russh::server::{self, Auth, Server as _, Session, VerifiedPublicKey};
    use russh::{Channel, ChannelId};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn commands_are_quoted_and_profile_scoped() {
        assert_eq!(list_command("").unwrap(), LIST);
        assert_eq!(
            list_command("it's").unwrap(),
            r"env MU_MOBILE_ACTIVITY=1 MU_MOBILE_PRS=1 mu --profile 'it'\''s' agent list --json --mobile"
        );
        assert_eq!(attach_command("", "ab-1.x").unwrap(), "mu attach --stdio 'ab-1.x'");
        assert_eq!(attach_command("w", "a1").unwrap(), "mu --profile 'w' attach --stdio 'a1'");
    }

    #[test]
    fn lifecycle_commands_quote_directories_sessions_and_ids() {
        assert_eq!(host_command("", None).unwrap(), "mu host --stdio");
        assert_eq!(host_command("w", Some("~/a b")).unwrap(), "cd ~/'a b' && mu --profile 'w' host --stdio");
        assert_eq!(host_command("", Some("~")).unwrap(), "cd ~ && mu host --stdio");
        assert_eq!(
            start_command("", "/w x; rm -rf /", None).unwrap(),
            "cd -- '/w x; rm -rf /' && mu agent --detach --mobile --owner ios"
        );
        assert_eq!(
            start_command("p", "/it's", Some("/s/$(id).jsonl")).unwrap(),
            r"cd -- '/it'\''s' && mu --profile 'p' agent --detach --mobile --owner ios --resume '/s/$(id).jsonl'"
        );
        assert_eq!(agent_command("", "stop", "a1").unwrap(), "mu agent stop 'a1'");
        assert_eq!(agent_command("w", "cancel", "a1").unwrap(), "mu --profile 'w' agent cancel 'a1'");
        assert_eq!(restart_command("", "a1", 30).unwrap(), "mu agent restart 'a1' --json --wait 30");
    }

    #[test]
    fn hostile_lifecycle_arguments_are_refused() {
        assert!(start_command("", "", None).is_err());
        assert!(start_command("", "/w\nx", None).is_err());
        assert!(start_command("", "/w", Some("-x")).is_err());
        assert!(start_command("", "/w", Some("a\0b")).is_err());
        assert!(host_command("", Some("/a\rb")).is_err());
        assert!(agent_command("", "stop", "-x").is_err());
        assert!(agent_command("", "stop;id", "a1").is_err());
        assert!(restart_command("", "a b", 1).is_err());
    }

    #[test]
    fn hostile_arguments_are_refused() {
        for id in ["", "-x", "a b", "a;b", "a'b", "a\nb"] {
            assert!(attach_command("", id).is_err(), "{id:?}");
        }
        for profile in ["-x", "a\nb"] {
            assert!(list_command(profile).is_err(), "{profile:?}");
        }
    }

    #[derive(Default)]
    struct Seen {
        commands: Vec<String>,
        replies: HashMap<String, (Vec<u8>, u32)>,
        logins: usize,
        closed: usize,
        /// Channels each connection accepts at a time; 0 for no limit.
        limit: usize,
        /// Set to leave the next channel open unanswered and hand its reply to the test.
        hold: Option<tokio::sync::mpsc::Sender<server::ChannelOpenHandle>>,
        /// What the `push` command channel read on stdin.
        stdin: Vec<u8>,
    }

    #[derive(Clone)]
    struct Fixture {
        seen: Arc<Mutex<Seen>>,
        open: usize,
        /// The channel running `mu push`, which collects stdin and answers `{}` at end of input.
        push: Option<ChannelId>,
    }

    impl server::Server for Fixture {
        type Handler = Self;
        fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
            self.clone()
        }
    }

    impl server::Handler for Fixture {
        type Error = russh::Error;

        async fn auth_publickey(&mut self, user: &str, _: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
            self.seen.lock().unwrap().logins += 1;
            Ok(if user == "smoke" { Auth::Accept } else { Auth::reject() })
        }

        async fn channel_open_session(
            &mut self,
            _: Channel<server::Msg>,
            reply: server::ChannelOpenHandle,
            _: &mut Session,
        ) -> Result<(), Self::Error> {
            let (hold, limit) = {
                let mut seen = self.seen.lock().unwrap();
                (seen.hold.take(), seen.limit)
            };
            if let Some(hold) = hold {
                let _ = hold.send(reply).await;
            } else if limit > 0 && self.open >= limit {
                reply.reject(russh::ChannelOpenFailure::ConnectFailed).await;
            } else {
                self.open += 1;
                reply.accept().await;
            }
            Ok(())
        }

        async fn channel_close(&mut self, _: ChannelId, _: &mut Session) -> Result<(), Self::Error> {
            self.open = self.open.saturating_sub(1);
            self.seen.lock().unwrap().closed += 1;
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            let command = String::from_utf8_lossy(data).into_owned();
            let reply = {
                let mut seen = self.seen.lock().unwrap();
                seen.commands.push(command.clone());
                seen.replies.get(&command).cloned()
            };
            if command == "ack-after-hello" {
                return Ok(());
            }
            session.channel_success(channel)?;
            if command.ends_with(" push") {
                self.push = Some(channel);
                return Ok(());
            }
            if command.contains("attach") {
                return Ok(());
            }
            let handle = session.handle();
            tokio::spawn(async move {
                let (body, status) = if let Some(reply) = reply {
                    reply
                } else if command.contains("'big'") {
                    (vec![b'x'; LIST_MAX_BYTES + 1], 0)
                } else if command.contains("'fail'") {
                    (Vec::new(), 3)
                } else {
                    (
                        serde_json::json!({"sources":false,"agents":[
                            {"id":"a1","kind":"agent","cwd":"/w","title":"T","state":"idle"},
                            {"id":"a2","kind":"tui","cwd":"/v","title":null,"state":"idle"}
                        ]})
                        .to_string()
                        .into_bytes(),
                        0,
                    )
                };
                for chunk in body.chunks(16 * 1024) {
                    let _ = handle.data(channel, chunk.to_vec()).await;
                }
                let _ = handle.exit_status_request(channel, status).await;
                let _ = handle.eof(channel).await;
                let _ = handle.close(channel).await;
            });
            Ok(())
        }

        async fn data(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
            if self.push == Some(channel) {
                self.seen.lock().unwrap().stdin.extend_from_slice(data);
                return Ok(());
            }
            if data == b"hello\n" {
                session.channel_success(channel)?;
            }
            session.data(channel, data.to_vec())?;
            Ok(())
        }

        async fn channel_eof(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
            if self.push == Some(channel) {
                session.data(channel, b"{}\n".to_vec())?;
                let handle = session.handle();
                tokio::spawn(async move {
                    let _ = handle.exit_status_request(channel, 0).await;
                    let _ = handle.eof(channel).await;
                    let _ = handle.close(channel).await;
                });
                return Ok(());
            }
            session.eof(channel)?;
            session.close(channel)?;
            Ok(())
        }
    }

    async fn start() -> (u16, String, Arc<Mutex<Seen>>) {
        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let pin = host_key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let config = Arc::new(server::Config {
            keys: vec![host_key],
            auth_rejection_time: Duration::from_millis(1),
            auth_rejection_time_initial: Some(Duration::ZERO),
            ..Default::default()
        });
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Seen::default()));
        let mut fixture = Fixture { seen: seen.clone(), open: 0, push: None };
        tokio::spawn(async move {
            let _ = fixture.run_on_socket(config, &listener).await;
        });
        (port, pin, seen)
    }

    fn connection(port: u16, user: &str, pin: &str) -> Connection {
        let identity = Arc::new(Identity::generate().unwrap());
        Connection::new(identity, "127.0.0.1".into(), port, user.into(), pin.into())
    }

    const AVAILABLE: &str = r#"{"version":"0.1.0 (b3b60b0b80c0) oh-my-pi crates 19.8.1","update":{"status":"available","tag":"mu-20261215-92f9e2cce42cac5abcecd9f85e6b5403e2f68b30"},"runtimes":{"claude":{"version":"2.1.353","latest":"2.1.355","status":"available"},"codex":{"version":"0.177.4","latest":"0.179.0","status":"available"},"antigravity":{"version":"1.6.2","latest":"1.6.2","status":"up_to_date"}}}"#;
    const CHECK_UPDATE: &str = "mu update --check --json";
    const RESTART_STALE: &str = "mu agent restart --stale --wait 0 --json";
    const LIST: &str = "env MU_MOBILE_ACTIVITY=1 MU_MOBILE_PRS=1 mu agent list --json --mobile";

    fn connect_client(client: &MobileClient, profile: &str) -> Arc<Mutex<Seen>> {
        let (port, pin, seen) = client.runtime.block_on(start());
        client.connect("127.0.0.1".into(), port, "smoke".into(), pin, profile.into()).unwrap();
        seen
    }

    fn reply(seen: &Mutex<Seen>, command: &str, body: &str, status: u32) {
        seen.lock().unwrap().replies.insert(command.into(), (body.as_bytes().to_vec(), status));
    }

    #[test]
    fn discovery_ignores_the_hosts_session_sources() {
        let client = MobileClient::new().unwrap();
        let (port, pin, seen) = client.runtime.block_on(start());
        reply(&seen, LIST, r#"{"sources":true,"agents":[{"id":"local","kind":"agent","cwd":"/w","state":"idle"}]}"#, 0);
        let overview = client.connect("127.0.0.1".into(), port, "smoke".into(), pin, String::new()).unwrap();
        assert_eq!(overview.agents.len(), 1);
        assert_eq!(overview.agents[0].id, "local");
        assert_eq!(client.agent_overview().unwrap(), overview);
        assert_eq!(seen.lock().unwrap().commands, [LIST, LIST]);
    }

    #[test]
    fn host_update_runs_only_the_fixed_profile_commands_and_reports_busy_and_waiting_agents() {
        let client = MobileClient::new().unwrap();
        let seen = connect_client(&client, "it's");
        let prefix = r"mu --profile 'it'\''s'";
        let check = format!("{prefix} update --check --json");
        let update_claude = format!("{prefix} update --runtime claude");
        let update_codex = format!("{prefix} update --runtime codex");
        let update_mu = format!("{prefix} update");
        let restart = format!("{prefix} agent restart --stale --wait 0 --json");
        reply(&seen, &check, AVAILABLE, 0);
        reply(&seen, &update_claude, "claude updated", 0);
        reply(&seen, &update_codex, "codex updated", 0);
        reply(&seen, &update_mu, "installer finished", 0);
        reply(
            &seen,
            &restart,
            concat!(
                "{\"id\":\"a\",\"status\":\"restarted\",\"reason\":null}\n",
                "{\"id\":\"b\",\"status\":\"failed\",\"reason\":\"still busy after 0 s\"}\n",
                "{\"id\":\"c\",\"status\":\"skipped_waiting\",\"reason\":\"waiting\"}\n"
            ),
            1,
        );
        let offer = client.check_host_update().unwrap();
        assert_eq!(offer.available_count(), 3);
        assert_eq!(offer.summary(), "3 updates available");
        let items = offer.items();
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].name, "mu");
        assert_eq!(items[0].detail, "0.1.0 (b3b60b0b80c0) → mu-20261215-92f9e2c");
        assert!(items[0].available);
        assert_eq!(items[1].name, "Claude Code");
        assert_eq!(items[1].detail, "2.1.353 → 2.1.355");
        assert!(items[1].available);
        assert_eq!(items[2].name, "Codex");
        assert_eq!(items[2].detail, "0.177.4 → 0.179.0");
        assert!(items[2].available);
        assert_eq!(items[3].name, "Antigravity");
        assert_eq!(items[3].detail, "1.6.2 · Up to date");
        assert!(!items[3].available);

        assert_eq!(
            client.install_host_software(offer.clone(), Some("claude".into())).unwrap(),
            "Updater finished · Check again to verify"
        );
        assert_eq!(
            client.install_host_software(offer.clone(), Some("codex".into())).unwrap(),
            "Updater finished · Check again to verify"
        );
        assert!(client.install_host_software(offer.clone(), Some("antigravity".into())).is_err());
        assert!(client.install_host_software(offer.clone(), Some("unknown".into())).is_err());
        assert_eq!(client.install_host_software(offer.clone(), None).unwrap(), "Updated");
        assert!(client.install_host_software(offer, None).is_err());
        assert_eq!(
            client.restart_stale_agents().unwrap(),
            "Restarted 1 stale agent, 1 busy (restart when idle), 1 waiting for an answer (left paused)"
        );
        assert_eq!(
            seen.lock().unwrap().commands,
            [list_command("it's").unwrap(), check, update_claude, update_codex, update_mu, restart,]
        );
    }

    #[test]
    fn host_update_confirmation_cannot_install_after_reconnect_even_after_checking_the_new_host() {
        let client = MobileClient::new().unwrap();
        let old = connect_client(&client, "");
        reply(&old, CHECK_UPDATE, AVAILABLE, 0);
        let old_offer = client.check_host_update().unwrap();
        let new = connect_client(&client, "");
        reply(&new, CHECK_UPDATE, AVAILABLE, 0);
        assert_eq!(client.check_host_update().unwrap().available_count(), 3);
        let err = client.install_host_software(old_offer, None).unwrap_err().to_string();
        assert!(err.contains("host connection changed"), "{err}");
        for seen in [old, new] {
            assert_eq!(seen.lock().unwrap().commands, [LIST, CHECK_UPDATE]);
        }
    }

    #[test]
    fn host_update_ignores_tags_without_an_available_update() {
        let client = MobileClient::new().unwrap();
        let seen = connect_client(&client, "");
        for (body, status, detail) in [
            (r#"{"status":"up_to_date","tag":"mu-new"}"#, 0, "old · Up to date"),
            (r#"{"status":"dev"}"#, 0, "old · Development build"),
            (r#"{"status":"no_releases"}"#, 0, "No releases have been published yet"),
            (r#"{"status":"unknown","reason":"offline"}"#, 1, "offline"),
        ] {
            reply(&seen, CHECK_UPDATE, &format!(r#"{{"version":"old","update":{body}}}"#), status);
            let offer = client.check_host_update().unwrap();
            assert_eq!(offer.available_count(), 0);
            assert_eq!(offer.items()[0].detail, detail);
            assert!(!offer.items()[0].available);
            assert!(client.install_host_software(offer, None).is_err());
        }
        assert_eq!(seen.lock().unwrap().commands, [LIST, CHECK_UPDATE, CHECK_UPDATE, CHECK_UPDATE, CHECK_UPDATE]);
    }

    #[test]
    fn host_update_does_not_report_success_for_unreadable_restart_output() {
        let client = MobileClient::new().unwrap();
        let seen = connect_client(&client, "");
        reply(&seen, CHECK_UPDATE, AVAILABLE, 0);
        reply(&seen, "mu update", "", 0);
        reply(&seen, RESTART_STALE, "not JSON", 0);
        assert_eq!(client.install_host_software(client.check_host_update().unwrap(), None).unwrap(), "Updated");
        let err = client.restart_stale_agents().unwrap_err().to_string();
        assert!(err.contains("mu update completed") && err.contains("Unreadable agent restart result"), "{err}");
    }

    #[test]
    fn host_update_distinguishes_install_failure_and_partial_restart_failure() {
        let client = MobileClient::new().unwrap();
        let seen = connect_client(&client, "");
        reply(&seen, CHECK_UPDATE, AVAILABLE, 0);
        reply(&seen, "mu update", "", 4);
        let err = client.install_host_software(client.check_host_update().unwrap(), None).unwrap_err().to_string();
        assert!(err.contains("agent restart was not run") && err.contains("status 4"), "{err}");
        assert_eq!(seen.lock().unwrap().commands, [LIST, CHECK_UPDATE, "mu update"]);

        reply(&seen, "mu update", "", 0);
        reply(
            &seen,
            RESTART_STALE,
            concat!("{\"id\":\"a\",\"status\":\"restarted\"}\n", "{\"id\":\"b\",\"status\":\"failed\"}\n"),
            1,
        );
        assert_eq!(client.install_host_software(client.check_host_update().unwrap(), None).unwrap(), "Updated");
        let err = client.restart_stale_agents().unwrap_err().to_string();
        assert!(err.contains("mu update completed") && err.contains("Restarted 1 stale agent, 1 failed"), "{err}");
        assert_eq!(
            seen.lock().unwrap().commands,
            [LIST, CHECK_UPDATE, "mu update", CHECK_UPDATE, "mu update", RESTART_STALE]
        );
    }

    /// Forwards to `port`. After `stall`, the connections made so far stay open but carry nothing more.
    async fn proxy(port: u16) -> (u16, Arc<tokio::sync::watch::Sender<usize>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let local = listener.local_addr().unwrap().port();
        let stall = Arc::new(tokio::sync::watch::Sender::new(0));
        let generation = stall.clone();
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let mut stalled = generation.subscribe();
                tokio::spawn(async move {
                    let mut server = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut client, &mut server) => return,
                        _ = stalled.changed() => {}
                    }
                    std::future::pending::<()>().await;
                });
            }
        });
        (local, stall)
    }

    #[tokio::test]
    async fn concurrent_and_later_commands_share_one_login() {
        let (port, pin, seen) = start().await;
        let conn = connection(port, "smoke", &pin);
        let other = conn.clone();
        let (a, b) = tokio::join!(conn.list("a"), other.list("b"));
        a.unwrap();
        b.unwrap();
        conn.list("c").await.unwrap();
        assert_eq!(seen.lock().unwrap().logins, 1);
    }

    #[tokio::test]
    async fn a_silent_transport_is_replaced_and_the_command_sent_once() {
        let (port, pin, seen) = start().await;
        let (port, stall) = proxy(port).await;
        let conn = connection(port, "smoke", &pin);
        conn.list("a").await.unwrap();
        stall.send_modify(|n| *n += 1);
        let (b, c) = tokio::join!(conn.list("b"), conn.list("c"));
        b.unwrap();
        c.unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.logins, 2);
        assert_eq!(seen.commands.len(), 3);
    }

    #[tokio::test]
    async fn a_refused_channel_takes_another_login_and_keeps_the_open_stream() {
        let (port, pin, seen) = start().await;
        seen.lock().unwrap().limit = 1;
        let conn = connection(port, "smoke", &pin);
        let mut s = conn.command_stream(&attach_command("", "a1").unwrap()).await.unwrap();
        assert_eq!(conn.list("w").await.unwrap().agents.len(), 2);
        assert_eq!(seen.lock().unwrap().logins, 2);
        s.write_all(b"ping\n").await.unwrap();
        let mut buf = [0u8; 5];
        s.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping\n");
    }

    #[tokio::test]
    async fn a_channel_confirmed_after_the_caller_left_is_closed() {
        let (port, pin, seen) = start().await;
        let conn = connection(port, "smoke", &pin);
        let (tx, mut held) = tokio::sync::mpsc::channel(1);
        seen.lock().unwrap().hold = Some(tx);
        let caller = tokio::spawn(async move { conn.run("true").await });
        let reply = held.recv().await.unwrap();
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        reply.accept().await;
        mu_testutil::wait_until("the abandoned channel closes", || seen.lock().unwrap().closed == 1).await;
    }

    #[tokio::test]
    async fn lists_agents_and_runs_the_scoped_command() {
        let (port, pin, seen) = start().await;
        assert!(Identity::generate().unwrap().public_key().unwrap().starts_with("ssh-ed25519 "));
        let conn = connection(port, "smoke", &pin);
        let agents = conn.list("w").await.unwrap().agents;
        assert_eq!(agents.len(), 2);
        assert_eq!((agents[0].id.as_str(), agents[0].title.as_str(), agents[0].cwd.as_str()), ("a1", "T", "/w"));
        assert_eq!(agents[1].title, "");
        assert_eq!(seen.lock().unwrap().commands, [list_command("w").unwrap()]);
    }

    #[tokio::test]
    async fn one_shot_input_reaches_stdin_not_the_command_line() {
        let (port, pin, seen) = start().await;
        let conn = connection(port, "smoke", &pin);
        let command = push_command("w").unwrap();
        let out = conn.run_with_input(&command, Some(b"{\"op\":\"remove\"}\n")).await.unwrap();
        assert_eq!(out, b"{}\n");
        let seen = seen.lock().unwrap();
        assert_eq!(seen.stdin, b"{\"op\":\"remove\"}\n");
        assert_eq!(seen.commands, ["mu --profile 'w' push"]);
    }

    #[test]
    fn the_push_command_is_profile_scoped_and_refuses_hostile_profiles() {
        assert_eq!(push_command("").unwrap(), "mu push");
        assert!(push_command("-x").is_err());
    }

    #[tokio::test]
    async fn a_wrong_pin_is_refused_and_named() {
        let (port, _, _) = start().await;
        let other = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let wrong = other.public_key().fingerprint(HashAlg::Sha256).to_string();
        let err = connection(port, "smoke", &wrong).run("true").await.unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("host key mismatch") && msg.contains(&wrong), "{msg}");
        let err = connection(port, "smoke", "nope").run("true").await.unwrap_err();
        assert!(err.to_string().contains("SHA256"), "{err}");
    }

    #[tokio::test]
    async fn a_refused_user_fails() {
        let (port, pin, _) = start().await;
        let err = connection(port, "root", &pin).run("true").await.unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("127.0.0.1") && msg.contains("refused the key"), "{msg}");
    }

    #[tokio::test]
    async fn list_is_bounded_and_reports_failure() {
        let (port, pin, _) = start().await;
        let conn = connection(port, "smoke", &pin);
        let err = conn.list("big").await.unwrap_err();
        assert!(err.to_string().contains("larger than"), "{err}");
        let err = conn.list("fail").await.unwrap_err();
        assert!(err.to_string().contains("status 3"), "{err}");
    }

    #[test]
    fn identity_keeps_an_imported_key() {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let want = key.public_key().to_openssh().unwrap();
        let id = Identity::from_key(key);
        assert_eq!(id.public_key().unwrap(), want);
        assert_eq!(id.key().public_key().to_openssh().unwrap(), want);
    }

    #[tokio::test]
    async fn the_hello_does_not_wait_a_round_trip_for_exec_confirmation() {
        let (port, pin, _) = start().await;
        let conn = connection(port, "smoke", &pin);
        let open = conn.stream("ack-after-hello".into(), Some(b"hello\n".to_vec()));
        let mut stream = tokio::time::timeout(Duration::from_secs(5), open).await.unwrap().unwrap();
        let mut buf = [0; 6];
        stream.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"hello\n");
    }

    #[tokio::test]
    async fn attach_streams_both_ways_and_ends_on_eof() {
        let (port, pin, seen) = start().await;
        let conn = connection(port, "smoke", &pin);
        let mut s = conn.command_stream(&attach_command("", "test1").unwrap()).await.unwrap();
        s.write_all(b"ping\n").await.unwrap();
        let mut buf = [0u8; 5];
        s.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping\n");
        s.shutdown().await.unwrap();
        let mut rest = Vec::new();
        s.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty());
        assert_eq!(seen.lock().unwrap().commands, ["mu attach --stdio 'test1'"]);
    }
}
