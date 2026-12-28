//! End-to-end checks: the real app (`app::start`) in a GPUI window over the real `mu` binary, with a private
//! `MU_HOME` whose key store points at a fake model server. The tests press the app's real key bindings, click what
//! the window draws (by debug selector), read the clipboard, and look at what the real `mu agent list` says. They
//! assert what a user sees, not model state over a fake.
//!
//! `scripts/gui-checks.sh` builds `mu` first and passes it as `MU_BIN`; run by hand, `target/debug/mu` is used and
//! must be built (`cargo build -p mu`).
//! The environment is the process's, so the tests run one at a time (`Env`).

mod journeys;
mod layout;
mod tree_spend;

use crate::launch::{self, AgentRow};
use crate::session::SessionView;
use crate::shell::Shell;
use gpui::{AppContext as _, Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext, WindowHandle};
use gpui_component::Root;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;

/// What the fake model says to a request: its body, as the model API would receive it.
pub type Say = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// A model turn that says `text`.
pub fn text_reply(text: &str) -> String {
    format!(
        "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"m1\"}}}}\n\n\
         event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n\
         event: content_block_delta\ndata: {}\n\n\
         event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
         event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}},\"usage\":{{\"input_tokens\":10,\"output_tokens\":2}}}}\n\n\
         event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}}),
    )
}

/// A model turn that calls `name` with `input`.
pub fn tool_reply(id: &str, name: &str, input: &Value) -> String {
    format!(
        "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"m1\"}}}}\n\n\
         event: content_block_start\ndata: {}\n\n\
         event: content_block_delta\ndata: {}\n\n\
         event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
         event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}},\"usage\":{{\"input_tokens\":10,\"output_tokens\":2}}}}\n\n\
         event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": input.to_string()}}),
    )
}

/// A model turn that thinks `thought`, says `text` and then calls `name` with `input`: three content blocks in one
/// message, as a model that explains what it is about to do sends it.
pub fn thought_text_and_tool_reply(thought: &str, text: &str, id: &str, name: &str, input: &Value) -> String {
    let events = [
        ("message_start", json!({"type": "message_start", "message": {"id": "m1"}})),
        (
            "content_block_start",
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
        ),
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": thought}}),
        ),
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "sig"}}),
        ),
        ("content_block_stop", json!({"type": "content_block_stop", "index": 0})),
        (
            "content_block_start",
            json!({"type": "content_block_start", "index": 1, "content_block": {"type": "text", "text": ""}}),
        ),
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 1, "delta": {"type": "text_delta", "text": text}}),
        ),
        ("content_block_stop", json!({"type": "content_block_stop", "index": 1})),
        (
            "content_block_start",
            json!({"type": "content_block_start", "index": 2,
                   "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}}),
        ),
        (
            "content_block_delta",
            json!({"type": "content_block_delta", "index": 2,
                   "delta": {"type": "input_json_delta", "partial_json": input.to_string()}}),
        ),
        ("content_block_stop", json!({"type": "content_block_stop", "index": 2})),
        (
            "message_delta",
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"},
                   "usage": {"input_tokens": 10, "output_tokens": 2}}),
        ),
        ("message_stop", json!({"type": "message_stop"})),
    ];
    events.iter().map(|(name, data)| format!("event: {name}\ndata: {data}\n\n")).collect()
}

fn write_events(sock: &mut std::net::TcpStream, body: &str, len: usize) -> std::io::Result<()> {
    write!(
        sock,
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {len}\r\nconnection: close\r\n\r\n{body}"
    )
}

/// A fake model API on a port of its own, answering each request as a server-sent stream.
fn serve(say: impl Fn(&str, &mut std::net::TcpStream) + Send + Sync + 'static) -> String {
    let say = Arc::new(say);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port for the fake model");
    let base = format!("http://{}", listener.local_addr().expect("its address"));
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let Ok(mut sock) = sock else { return };
            let say = say.clone();
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    let n = sock.read(&mut chunk).unwrap_or(0);
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf);
                    let Some(p) = text.find("\r\n\r\n") else {
                        if n == 0 {
                            return;
                        }
                        continue;
                    };
                    let len = text[..p]
                        .to_lowercase()
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()))
                        .unwrap_or(0);
                    if buf.len() >= p + 4 + len || n == 0 {
                        break;
                    }
                }
                say(&String::from_utf8_lossy(&buf), &mut sock);
            });
        }
    });
    base
}

/// The title requests mu sends on its own; their timing is not fixed, so a model answers them apart.
pub fn is_title_request(body: &str) -> bool {
    body.contains("3–7 word title")
}

static ENV: RwLock<()> = RwLock::new(());

/// A shared turn on the process's environment, for a test outside this module that reads `MU_HOME` (the blob store)
/// and so must not run while an end-to-end test, which takes the turn alone, points it elsewhere. Held by a test for
/// its whole run, never by a thread beyond it: a second call on a thread that holds one can wait on a writer.
pub fn env_turn() -> RwLockReadGuard<'static, ()> {
    ENV.read().unwrap_or_else(|e| e.into_inner())
}

/// The process's environment for one end-to-end test: a private `MU_HOME` with a key for the fake model, a working
/// directory, and the real `mu`. Held for the test's whole run (the tests take turns); dropping it stops every agent
/// still listed and puts the environment back.
pub struct Env {
    _turn: RwLockWriteGuard<'static, ()>,
    pub home: mu_testutil::TempDir,
    pub work: mu_testutil::TempDir,
    pub mu: PathBuf,
    saved: Vec<(&'static str, Option<OsString>)>,
    cwd: PathBuf,
}

const VARS: [&str; 9] =
    ["MU_HOME", "MU_TEST_HOME", "HOME", "MU_BIN", "MU_PROFILE", "OMP_PROFILE", "PI_PROFILE", "PATH", "MU_SSH_PROGRAM"];

impl Env {
    /// `config` is the text of `config.toml`; `say` answers the fake model.
    pub fn new(config: &str, say: Say) -> Self {
        Self::streaming(config, move |request, sock| {
            let events = say(request);
            let _ = write_events(sock, &events, events.len());
        })
    }

    fn streaming(config: &str, say: impl Fn(&str, &mut std::net::TcpStream) + Send + Sync + 'static) -> Self {
        let turn = ENV.write().unwrap_or_else(|e| e.into_inner());
        let mu = mu_bin();
        let home = mu_testutil::tmp();
        let work = mu_testutil::tmp();
        let base = serve(say);
        let store = json!({"version": 1, "providers": {"anthropic": {"key": "sk-test-key", "baseUrl": base}}});
        std::fs::write(home.join("auth.json"), store.to_string()).expect("the key store");
        std::fs::write(home.join("config.toml"), config).expect("config.toml");
        std::fs::write(home.join("models.toml"), "[sets.main]\ndefault = \"anthropic/claude-sonnet-5-5\"\n")
            .expect("models.toml");
        std::fs::create_dir_all(home.join("empty-bin")).expect("an empty bin");
        let saved = VARS.iter().map(|k| (*k, std::env::var_os(k))).collect();
        let cwd = std::env::current_dir().expect("the current directory");
        std::env::set_current_dir(work.path()).expect("the working directory");
        // SAFETY: the tests of this module take turns on `ENV`, and no other test of the crate reads these.
        unsafe {
            std::env::set_var("MU_HOME", home.path());
            std::env::set_var("MU_TEST_HOME", home.path());
            std::env::set_var("HOME", home.path());
            std::env::set_var("MU_BIN", &mu);
            std::env::set_var("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
            for k in ["MU_PROFILE", "OMP_PROFILE", "PI_PROFILE"] {
                std::env::remove_var(k);
            }
        }
        Self { _turn: turn, home, work, mu, saved, cwd }
    }

    /// `new`, plus a remote named `here` (`[remote.here]` in `config.toml`, reached through a fake ssh that runs the
    /// command on this machine, so its agents are real `mu` agents here) and one named `broken` (its start command
    /// exits 1 with a message), both listed through `[sessions] sources`, as the app finds remotes. The fake ssh
    /// fails while `offline` exists in the home, and writes the pid of each `--watch` command to `watch-pid`.
    pub fn with_remote(config: &str, say: Say) -> Self {
        Self::with_remotes(config, say, false)
    }

    /// `with_remote`, plus two remotes that run scripts: `stale` offers an update (which touches `stale-updated` in
    /// the home and answers it ran; its `stale_agents` is 2 until then) and `old`, whose one agent speaks wire 25
    /// until its update (which touches `old-updated`) has run. Each attach of `old` appends the wire it spoke to
    /// `old-attaches`.
    pub fn with_fleet(config: &str, say: Say) -> Self {
        Self::with_remotes(config, say, true)
    }

    fn with_remotes(config: &str, say: Say, fleet: bool) -> Self {
        let env = Self::new(config, say);
        let script = |name: &str, body: String| {
            let path = env.home.join(name);
            mu_testutil::write_executable(&path, format!("#!/bin/sh\n{body}\n"));
            path
        };
        let fails = script("broken-new", "echo 'broken: no route to host' >&2\nexit 1".into());
        let source = script(
            "broken-source",
            format!("echo '{}'", json!({"remote": "broken", "new": [fails.display().to_string()]})),
        );
        let mut sources = vec![
            vec![env.mu.display().to_string(), "remote".to_string(), "rows".to_string()],
            vec![source.display().to_string()],
        ];
        if fleet {
            let said = |remote: &str| {
                json!({"remote": remote, "status": "updated", "from": "1", "to": "2", "reason": null,
                       "restart": {"restarted": 2, "skipped_waiting": 0, "failed": 0, "agents": []}})
            };
            let touching = |name: &str, remote: &str| {
                let marker = env.home.join(format!("{remote}-updated"));
                script(name, format!("touch '{}'\necho '{}'", marker.display(), said(remote)))
            };
            let stale_update = touching("stale-update", "stale");
            let old_update = touching("old-update", "old");
            let hello = |wire: u32| {
                let host = json!({"home": "/tmp", "profile_home": "/tmp", "tmp": "/tmp", "cwd": "/tmp"});
                json!({"hello": {"wire": wire, "version": "1", "host": host}})
            };
            let (updated, log) = (env.home.join("old-updated"), env.home.join("old-attaches"));
            let old_attach = script(
                "old-attach",
                format!(
                    "read hello\nif [ -e '{u}' ]; then echo 27 >> '{l}'; echo '{good}'; cat > /dev/null\n\
                     else echo 25 >> '{l}'; echo '{old}'; fi",
                    u = updated.display(),
                    l = log.display(),
                    good = hello(27),
                    old = hello(25),
                ),
            );
            let stale =
                |n: u32| json!({"remote": "stale", "update": [stale_update.display().to_string()], "stale_agents": n});
            let status = script(
                "old-status",
                format!("echo '{}'", json!({"version":"1", "update":{"status":"available","tag":"2"}})),
            );
            let old = json!({"remote": "old", "update": [old_update.display().to_string()], "status":[status.display().to_string()]});
            let old_row = json!({"id": "oldagent", "cwd": "/tmp", "started": 1, "title": "Old agent", "host": "old",
                                 "attach": [old_attach.display().to_string()]});
            let fleet_source = script(
                "fleet-source",
                format!(
                    "if [ -e '{}' ]; then echo '{}'; else echo '{}'; fi\necho '{old}'\necho '{old_row}'",
                    env.home.join("stale-updated").display(),
                    stale(0),
                    stale(2),
                ),
            );
            sources.push(vec![fleet_source.display().to_string()]);
        }
        let mut text = std::fs::read_to_string(env.home.join("config.toml")).expect("config.toml");
        text.push_str(&format!("\n[sessions]\nsources = {}\n", json!(sources)));
        text.push_str("\n[remote.here]\nhost = \"here\"\n");
        std::fs::write(env.home.join("config.toml"), text).expect("config.toml");
        let (offline, pid) = (env.home.join("offline"), env.home.join("watch-pid"));
        let ssh = script(
            "fake-ssh",
            format!(
                "for last; do :; done\nif [ -e '{}' ]; then echo 'no route to host' >&2; exit 1; fi\n\
                 cd \"$HOME\" || exit 1\ncase \"$last\" in *--watch*) echo $$ > '{}'; exec sh -c \"exec $last\" ;; esac\nexec sh -c \"$last\"",
                offline.display(),
                pid.display()
            ),
        );
        let dirs = env.mu.parent().into_iter().map(|d| d.display().to_string());
        let path = dirs.chain(["/usr/bin".into(), "/bin".into(), "/usr/sbin".into(), "/sbin".into()]);
        // SAFETY: see `new`.
        unsafe {
            std::env::set_var("PATH", path.collect::<Vec<_>>().join(":"));
            std::env::set_var("MU_SSH_PROGRAM", &ssh);
        }
        env
    }

    /// From now on the app's `mu agent --detach` fails with `why` on stderr; everything else runs the real `mu`.
    pub fn agents_fail_to_start(&self, why: &str) {
        let script = self.home.path().join("mu-that-cannot-start-agents");
        let text = format!(
            "#!/bin/sh\nif [ \"$1\" = agent ] && [ \"$2\" = --detach ]; then echo '{why}' >&2; exit 1; fi\nexec '{}' \"$@\"\n",
            self.mu.display()
        );
        mu_testutil::write_executable(&script, text);
        // SAFETY: see `new`.
        unsafe { std::env::set_var("MU_BIN", &script) };
    }

    /// The profile the window runs on: the process's, which is the test's private one.
    pub fn home(&self) -> mu_common::paths::Home {
        mu_common::paths::Home::from_env()
    }

    /// The real `mu` under that profile, as the app runs it.
    pub fn mu(&self) -> launch::Mu {
        launch::Mu::with_bin(&self.mu, &self.home())
    }

    /// The agents `mu agent list` shows now.
    pub fn agents(&self) -> Vec<AgentRow> {
        crate::guard::background(|| launch::list_agents(&self.mu())).expect("mu agent list")
    }

    /// An agent started here as the app would, with `start`'s settings: its id. The test's thread is the window's, so
    /// the blocking call says it is background work.
    pub fn start_agent(&self, start: &launch::AgentStart) -> String {
        crate::guard::background(|| launch::start_agent(&self.mu(), self.work.path(), start)).expect("an agent")
    }

    /// The ids `started.json` holds.
    pub fn started(&self) -> launch::Started {
        crate::guard::background(|| launch::Started::load(&launch::Started::path(&self.home())))
    }

    /// The profile `name`, with the key store, models and config of the private home: a window on it can start an
    /// agent the fake model answers.
    pub fn profile(&self, name: &str) -> mu_common::paths::Home {
        let other = self.home().with_profile(Some(name.to_string()));
        std::fs::create_dir_all(other.profile_home()).expect("the profile's folder");
        for file in ["auth.json", "models.toml", "config.toml"] {
            std::fs::copy(self.home.join(file), other.profile_home().join(file)).expect("a profile file");
        }
        other
    }

    /// The agents `mu agent list` shows under `home`'s profile.
    pub fn agents_in(&self, home: &mu_common::paths::Home) -> Vec<AgentRow> {
        let mu = launch::Mu::with_bin(&self.mu, home);
        crate::guard::background(|| launch::list_agents(&mu)).expect("mu agent list")
    }

    /// An agent started under `home`'s profile: its id.
    pub fn start_agent_in(&self, home: &mu_common::paths::Home, start: &launch::AgentStart) -> String {
        let mu = launch::Mu::with_bin(&self.mu, home);
        crate::guard::background(|| launch::start_agent(&mu, self.work.path(), start)).expect("an agent")
    }

    /// A stored session of `turns` turns (a prompt `q<n>`, a `bash` call, its result and a reply, the result and the
    /// reply `kb` KB long), and a detached agent resumed on it: its id. The file is the agent's, so it is what
    /// `history_page` reads.
    pub fn long_session(&self, turns: usize, kb: usize) -> String {
        self.stored_session(&vec![(1, kb, kb); turns])
    }

    /// A stored session with a turn `q<n>` for each `(calls, result_kb, reply_kb)`: that many `bash` calls with
    /// results `result_kb` KB long, then a reply `reply_kb` KB long; and a detached agent resumed on it: its id.
    pub fn stored_session(&self, turns: &[(usize, usize, usize)]) -> String {
        let file = self.home.path().join("long-session.jsonl");
        let mut out = std::io::BufWriter::new(std::fs::File::create(&file).expect("the session file"));
        let header = json!({"type":"session","version":3,"id":"00000000-0000-4000-8000-000000000001",
            "timestamp":"2026-11-30T00:00:00.000Z","cwd":self.work.path()});
        writeln!(out, "{header}").unwrap();
        let filler = |kb: usize| "x".repeat(kb * 1024);
        let usage = json!({"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"total":0.0}});
        let (mut parent, mut n) = (Value::Null, 0u64);
        let mut entry = |message: Value| {
            n += 1;
            let id = format!("e{n:08x}");
            writeln!(out, "{}", json!({"type":"message","id":id,"parentId":parent,"message":message})).unwrap();
            parent = json!(id);
        };
        let assistant = |blocks: Value, stop: &str| {
            json!({"role":"assistant","content":blocks,"api":"a","provider":"p","model":"m","usage":usage,
                   "stopReason":stop,"timestamp":2})
        };
        for (i, &(calls, result_kb, reply_kb)) in (1..).zip(turns) {
            entry(json!({"role":"user","content":format!("q{i}"),"timestamp":1}));
            for c in 0..calls {
                let id = format!("c{i}-{c}");
                let call = json!([{"type":"toolCall","id":id,"name":"bash","arguments":{"command":"ls"}}]);
                entry(assistant(call, "toolUse"));
                entry(json!({"role":"toolResult","toolCallId":id,"toolName":"bash",
                             "content":[{"type":"text","text":filler(result_kb)}],"isError":false,"timestamp":3}));
            }
            entry(assistant(json!([{"type":"text","text":filler(reply_kb)}]), "stop"));
        }
        drop(entry);
        out.flush().unwrap();
        drop(out);
        let owner = format!("gui:{}", std::process::id());
        let started = std::process::Command::new(&self.mu)
            .args(["agent", "--detach", "--owner", &owner, "--model", "anthropic/claude-sonnet-5-5", "--resume"])
            .arg(&file)
            .current_dir(self.work.path())
            .output()
            .expect("mu agent --detach");
        assert!(started.status.success(), "{}", String::from_utf8_lossy(&started.stderr));
        let line = String::from_utf8_lossy(&started.stdout).lines().find(|l| !l.trim().is_empty()).unwrap().to_string();
        serde_json::from_str::<Value>(&line).unwrap()["id"].as_str().expect("an id").to_string()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        // First: a panic below must not leave the process in `work`, which is deleted, for the next test.
        let _ = std::env::set_current_dir(&self.cwd);
        for row in self.agents() {
            let _ = crate::guard::background(|| launch::stop_agent(&self.mu(), &row.id));
        }
        // SAFETY: see `new`.
        unsafe {
            for (k, v) in &self.saved {
                match v {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
    }
}

/// The `mu` the checks run: `MU_BIN`, else the workspace's debug build.
fn mu_bin() -> PathBuf {
    if let Some(p) = std::env::var_os("MU_BIN").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let built = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/mu");
    assert!(built.is_file(), "build mu first (`cargo build -p mu`) or set MU_BIN: {} is missing", built.display());
    built.canonicalize().expect("mu's path")
}

/// Bound stalled journeys by frames, not the machine's speed. GPUI timers use the simulated clock;
/// real host processes and I/O threads run independently of it.
pub fn poll<T>(
    owner: &mut T,
    window: fn(&mut T) -> &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut T) -> bool,
    why: impl Fn(&mut T) -> String,
) {
    const MAX_FRAMES: usize = 1024;
    for _ in 0..MAX_FRAMES {
        let vcx = window(owner);
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        if done(owner) {
            return;
        }
        std::thread::yield_now();
        window(owner).executor().advance_clock(Duration::from_millis(16));
    }
    panic!("still waiting for {what} after {MAX_FRAMES} frames\n{}", why(owner));
}

/// The running app: its window, its shell, and the context to drive it.
pub struct App {
    pub window: WindowHandle<Root>,
    pub shell: Entity<Shell>,
    pub vcx: VisualTestContext,
}

impl App {
    /// `app::start` in a test window.
    pub fn launch(cx: &mut TestAppContext) -> Self {
        Self::launch_as(cx, false)
    }

    /// `launch`, with `chosen` as `--profile` on the command line makes it (see `app::Launch::read`).
    pub fn launch_as(cx: &mut TestAppContext, chosen: bool) -> Self {
        cx.update(gpui_component::init);
        cx.executor().allow_parking();
        // The real app reads before its window exists; a second launch in one test runs after the first marked the
        // thread, so the read says it is background work.
        let launch = crate::guard::background(|| crate::app::Launch::read(mu_common::paths::Home::from_env(), chosen));
        let started = cx.update(|cx| crate::app::start(cx, launch));
        let (window, shell) = started.expect("the window opens");
        let vcx = VisualTestContext::from_window(window.into(), cx);
        Self { window, shell, vcx }
    }

    /// A new window on `profile` (`None`: the default), opened as New Window does, once it is there.
    pub fn open_window(&mut self, cx: &mut TestAppContext, profile: Option<&str>) -> App {
        let before = self.vcx.update(|_, cx| crate::windows::all(cx).len());
        let home = mu_common::paths::Home::from_env().with_profile(profile.map(str::to_string));
        self.vcx.update(|_, cx| crate::app::new_window(cx, home));
        self.wait_for("the new window", |app| app.vcx.update(|_, cx| crate::windows::all(cx).len()) == before + 1);
        self.nth_window(cx, before)
    }

    /// The `n`th main window, in the order they opened.
    pub fn nth_window(&mut self, cx: &mut TestAppContext, n: usize) -> App {
        let entry = self.vcx.update(|_, cx| crate::windows::all(cx).into_iter().nth(n).expect("that window"));
        let (window, shell) = (entry.handle, entry.shell().expect("its shell"));
        let vcx = VisualTestContext::from_window(window.into(), cx);
        App { window, shell, vcx }
    }

    /// The first session tile.
    pub fn session(&mut self) -> Entity<SessionView> {
        self.shell.read_with(&self.vcx, |s, _| s.session_views().into_iter().next().expect("a session tile"))
    }

    /// The session tile made last.
    pub fn newest_session(&mut self) -> Entity<SessionView> {
        self.shell.read_with(&self.vcx, |s, _| s.session_views().into_iter().last().expect("a session tile"))
    }

    pub fn wait_for(&mut self, what: &str, done: impl FnMut(&mut Self) -> bool) {
        poll(self, |app| &mut app.vcx, what, done, Self::describe);
    }

    /// Fixture changes must not depend on the source worker's retry backoff.
    pub fn refresh_sources(&mut self, what: &str, done: impl FnMut(&mut Self) -> bool) {
        self.shell.read_with(&self.vcx, |s, cx| s.hub().read(cx).refresh_sources());
        self.wait_for(what, done);
    }

    /// Runs everything that is queued, background work included, and draws a frame: what a check that nothing more
    /// happens looks after. No time passes, so timers do not fire.
    pub fn drain(&mut self) {
        self.vcx.run_until_parked();
        self.vcx.update(|window, cx| window.draw(cx).clear(cx));
    }

    /// What the first tile shows, for a failed wait.
    fn describe(&mut self) -> String {
        let views = self.shell.read_with(&self.vcx, |s, _| s.session_views());
        views
            .iter()
            .map(|v| {
                self.vcx.read_entity(v, |v, cx| {
                    format!(
                        "tile: ready {}, dock {}, composer {:?}, transcript:\n{}",
                        v.ready(),
                        v.dock_name(),
                        v.composer_text(cx),
                        v.transcript_text()
                    )
                })
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Presses the keys as the window's bindings see them (`"cmd-q"`, `"enter"`, `"h i"`).
    pub fn press(&mut self, keys: &str) {
        self.vcx.simulate_keystrokes(keys);
    }

    /// Types text into whatever has the focus, as the input method would.
    pub fn type_text(&mut self, text: &str) {
        self.vcx.simulate_input(text);
    }

    /// The bounds of the element a view marked with `debug_selector`.
    pub fn bounds(&mut self, selector: &'static str) -> Option<Bounds<Pixels>> {
        self.vcx.debug_bounds(selector)
    }

    /// Clicks the centre of the element marked `selector`.
    pub fn click(&mut self, selector: &'static str) {
        let b = self.bounds(selector).unwrap_or_else(|| panic!("nothing is drawn with the selector `{selector}`"));
        self.vcx.simulate_click(b.center(), Modifiers::none());
    }

    /// Presses at `from`, moves to `to` with the button held, and lets go.
    pub fn drag(&mut self, from: gpui::Point<Pixels>, to: gpui::Point<Pixels>) {
        let none = Modifiers::none();
        self.vcx.simulate_mouse_down(from, gpui::MouseButton::Left, none);
        self.vcx.simulate_mouse_move(to, gpui::MouseButton::Left, none);
        self.vcx.simulate_mouse_up(to, gpui::MouseButton::Left, none);
    }

    /// The clipboard's text.
    pub fn clipboard(&mut self) -> Option<String> {
        self.vcx.read_from_clipboard().and_then(|c| c.text())
    }
}
