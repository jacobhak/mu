//! SSH exec channels for agent discovery and attachment.

use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use russh::client::{self, Handle, Msg};
use russh::keys::{Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{ChannelMsg, ChannelStream};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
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
    pub async fn connect(&self, host: &str, port: u16, user: &str, pin: &str) -> Result<Connection> {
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
            let auth = handle.authenticate_publickey(user, key).await?;
            anyhow::ensure!(auth.success(), "the server refused the key for user {user}");
            Ok::<_, anyhow::Error>(handle)
        };
        let outcome = tokio::time::timeout(CONNECT_TIMEOUT, attempt)
            .await
            .map_err(|_| anyhow::anyhow!("connecting to {host}:{port} timed out"))?;
        match outcome {
            Ok(handle) => Ok(Connection { handle: Arc::new(handle) }),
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

pub struct Connection {
    handle: Arc<Handle<Pinned>>,
}

impl Connection {
    pub async fn list(&self, profile: &str) -> Result<Vec<crate::Agent>> {
        let command = list_command(profile)?;
        let out = tokio::time::timeout(LIST_TIMEOUT, self.run(&command))
            .await
            .map_err(|_| anyhow::anyhow!("listing agents timed out"))??;
        let text = std::str::from_utf8(&out).context("agent list is not UTF-8")?;
        Ok(crate::lifecycle::parse_agents(text)?
            .into_iter()
            .map(|row| crate::Agent { id: row.id, title: row.title, cwd: row.cwd })
            .collect())
    }

    /// The protocol stream of `mu host --stdio`, started in `cwd` when given (`~` and `~/…` expand on the host).
    pub async fn host_stream(
        &self,
        profile: &str,
        cwd: Option<&str>,
    ) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + 'static> {
        self.stream(host_command(profile, cwd)?).await
    }

    /// The protocol stream of `mu host --stdio --sources`: a host process that also runs the SSH host's session
    /// sources, which is what makes the host a gateway.
    pub async fn gateway_stream(&self, profile: &str) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + 'static> {
        self.stream(gateway_command(profile)?).await
    }

    /// The protocol stream of a command: its stdout is read, what is written goes to its stdin, and stderr is
    /// dropped. Reads end when the command closes its stdout. Used for `mu attach --stdio` and for the attach
    /// command a gateway source printed.
    pub(crate) async fn command_stream(
        &self,
        command: &str,
    ) -> Result<impl AsyncRead + AsyncWrite + Unpin + Send + 'static> {
        self.stream(command.to_owned()).await
    }

    async fn stream(&self, command: String) -> Result<AttachStream> {
        let mut channel = self.handle.channel_open_session().await.context("open channel")?;
        channel.exec(true, command).await.context("start command")?;
        loop {
            match channel.wait().await {
                Some(ChannelMsg::Success) => break,
                Some(ChannelMsg::Failure) => bail!("the server refused to run the command"),
                Some(_) => {}
                None => bail!("the connection closed before the command started"),
            }
        }
        Ok(AttachStream { inner: channel.into_stream(), _conn: self.handle.clone() })
    }

    /// Runs `command`, returning its stdout; a non-zero exit is an error carrying the start of stderr.
    pub(crate) async fn run(&self, command: &str) -> Result<Vec<u8>> {
        let mut channel = self.handle.channel_open_session().await.context("open channel")?;
        channel.exec(true, command).await.context("start command")?;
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
        match status {
            Some(0) => Ok(out),
            Some(n) => bail!("mu exited with status {n}: {}", String::from_utf8_lossy(&err).trim()),
            None => bail!("the command ended without an exit status"),
        }
    }
}

struct AttachStream {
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

fn mu(profile: &str) -> Result<String> {
    check_profile(profile)?;
    Ok(if profile.is_empty() { "mu".to_owned() } else { format!("mu --profile {}", quote(profile)) })
}

pub(crate) fn list_command(profile: &str) -> Result<String> {
    Ok(format!("{} agent list --json", mu(profile)?))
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

pub(crate) fn gateway_command(profile: &str) -> Result<String> {
    Ok(format!("{} host --stdio --sources", mu(profile)?))
}

/// `mu agent --detach` in `cwd`, resuming the session file or id `resume` when given. Prints `{"id":ID}`.
pub(crate) fn start_command(profile: &str, cwd: &str, resume: Option<&str>) -> Result<String> {
    let mut command = format!("{} agent --detach --owner ios", mu(profile)?);
    if let Some(resume) = resume {
        check_text("session", resume, true)?;
        command.push_str(&format!(" --resume {}", quote(resume)));
    }
    in_dir(Some(cwd), command)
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
    use super::*;
    use russh::server::{self, Auth, Server as _, Session, VerifiedPublicKey};
    use russh::{Channel, ChannelId};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn commands_are_quoted_and_profile_scoped() {
        assert_eq!(list_command("").unwrap(), "mu agent list --json");
        assert_eq!(list_command("it's").unwrap(), r"mu --profile 'it'\''s' agent list --json");
        assert_eq!(attach_command("", "ab-1.x").unwrap(), "mu attach --stdio 'ab-1.x'");
        assert_eq!(attach_command("w", "a1").unwrap(), "mu --profile 'w' attach --stdio 'a1'");
    }

    #[test]
    fn lifecycle_commands_quote_directories_sessions_and_ids() {
        assert_eq!(host_command("", None).unwrap(), "mu host --stdio");
        assert_eq!(host_command("w", Some("~/a b")).unwrap(), "cd ~/'a b' && mu --profile 'w' host --stdio");
        assert_eq!(host_command("", Some("~")).unwrap(), "cd ~ && mu host --stdio");
        assert_eq!(gateway_command("").unwrap(), "mu host --stdio --sources");
        assert_eq!(gateway_command("w").unwrap(), "mu --profile 'w' host --stdio --sources");
        assert!(gateway_command("-x").is_err());
        assert_eq!(
            start_command("", "/w x; rm -rf /", None).unwrap(),
            "cd -- '/w x; rm -rf /' && mu agent --detach --owner ios"
        );
        assert_eq!(
            start_command("p", "/it's", Some("/s/$(id).jsonl")).unwrap(),
            r"cd -- '/it'\''s' && mu --profile 'p' agent --detach --owner ios --resume '/s/$(id).jsonl'"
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

    #[derive(Clone)]
    struct Fixture {
        commands: Arc<Mutex<Vec<String>>>,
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
            Ok(if user == "smoke" { Auth::Accept } else { Auth::reject() })
        }

        async fn channel_open_session(
            &mut self,
            _: Channel<server::Msg>,
            reply: server::ChannelOpenHandle,
            _: &mut Session,
        ) -> Result<(), Self::Error> {
            reply.accept().await;
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            let command = String::from_utf8_lossy(data).into_owned();
            self.commands.lock().unwrap().push(command.clone());
            session.channel_success(channel)?;
            if command.contains("attach") {
                return Ok(());
            }
            let handle = session.handle();
            tokio::spawn(async move {
                let (body, status): (Vec<u8>, u32) = if command.contains("'big'") {
                    (vec![b'x'; LIST_MAX_BYTES + 1], 0)
                } else if command.contains("'fail'") {
                    (Vec::new(), 3)
                } else {
                    (
                        b"{\"id\":\"a1\",\"cwd\":\"/w\",\"title\":\"T\"}\n\n{\"id\":\"a2\",\"cwd\":\"/v\",\"title\":null}\n"
                            .to_vec(),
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
            session.data(channel, data.to_vec())?;
            Ok(())
        }

        async fn channel_eof(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
            session.eof(channel)?;
            session.close(channel)?;
            Ok(())
        }
    }

    async fn start() -> (u16, String, Arc<Mutex<Vec<String>>>) {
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
        let commands = Arc::new(Mutex::new(Vec::new()));
        let mut fixture = Fixture { commands: commands.clone() };
        tokio::spawn(async move {
            let _ = fixture.run_on_socket(config, &listener).await;
        });
        (port, pin, commands)
    }

    #[tokio::test]
    async fn lists_agents_and_runs_the_scoped_command() {
        let (port, pin, commands) = start().await;
        let id = Identity::generate().unwrap();
        assert!(id.public_key().unwrap().starts_with("ssh-ed25519 "));
        let conn = id.connect("127.0.0.1", port, "smoke", &pin).await.unwrap();
        let agents = conn.list("w").await.unwrap();
        assert_eq!(agents.len(), 2);
        assert_eq!((agents[0].id.as_str(), agents[0].title.as_str(), agents[0].cwd.as_str()), ("a1", "T", "/w"));
        assert_eq!(agents[1].title, "");
        assert_eq!(commands.lock().unwrap().as_slice(), ["mu --profile 'w' agent list --json"]);
    }

    #[tokio::test]
    async fn a_wrong_pin_is_refused_and_named() {
        let (port, _, _) = start().await;
        let other = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let wrong = other.public_key().fingerprint(HashAlg::Sha256).to_string();
        let err = Identity::generate().unwrap().connect("127.0.0.1", port, "smoke", &wrong).await.err().unwrap();
        let msg = err.to_string();
        assert!(msg.contains("host key mismatch") && msg.contains(&wrong), "{msg}");
        let err = Identity::generate().unwrap().connect("127.0.0.1", port, "smoke", "nope").await.err().unwrap();
        assert!(err.to_string().contains("SHA256"), "{err}");
    }

    #[tokio::test]
    async fn a_refused_user_fails() {
        let (port, pin, _) = start().await;
        let err = Identity::generate().unwrap().connect("127.0.0.1", port, "root", &pin).await.err().unwrap();
        let msg = err.to_string();
        assert!(msg.contains("127.0.0.1") && msg.contains("refused the key"), "{msg}");
    }

    #[tokio::test]
    async fn list_is_bounded_and_reports_failure() {
        let (port, pin, _) = start().await;
        let conn = Identity::generate().unwrap().connect("127.0.0.1", port, "smoke", &pin).await.unwrap();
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
    async fn run_returns_stdout_of_an_arbitrary_command() {
        let (port, pin, commands) = start().await;
        let conn = Identity::generate().unwrap().connect("127.0.0.1", port, "smoke", &pin).await.unwrap();
        let out = conn.run(&agent_command("", "stop", "a1").unwrap()).await.unwrap();
        assert!(!out.is_empty());
        assert_eq!(commands.lock().unwrap().as_slice(), ["mu agent stop 'a1'"]);
    }

    #[tokio::test]
    async fn attach_streams_both_ways_and_ends_on_eof() {
        let (port, pin, commands) = start().await;
        let conn = Identity::generate().unwrap().connect("127.0.0.1", port, "smoke", &pin).await.unwrap();
        let mut s = conn.command_stream(&attach_command("", "test1").unwrap()).await.unwrap();
        s.write_all(b"ping\n").await.unwrap();
        let mut buf = [0u8; 5];
        s.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping\n");
        s.shutdown().await.unwrap();
        let mut rest = Vec::new();
        s.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty());
        assert_eq!(commands.lock().unwrap().as_slice(), ["mu attach --stdio 'test1'"]);
    }
}
