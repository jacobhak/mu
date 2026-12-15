//! `mu update`: release check and self-update through the public GitHub API (via `curl`), falling back to
//! an authenticated `gh` when the repo is private.
//! Releases are tagged `mu-YYYYMMDD-<sha>`; the installed build knows its own sha.

pub mod runtimes;
use anyhow::{Result, bail};
use mu_common::paths;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const REPO: &str = "jacobhak/mu";
const CACHE_TTL_SECS: u64 = 24 * 3600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    UpToDate {
        tag: String,
    },
    Available {
        tag: String,
        ahead: u64,
    },
    /// The installed build is dirty (by its sha or by the installer's marker), unknown, or not on the release lineage.
    Dev {
        sha: String,
    },
    NoReleases,
    /// curl missing, offline, or rate limited.
    Unknown(String),
}

impl Status {
    pub fn describe(&self) -> String {
        match self {
            Status::UpToDate { tag } => format!("mu is up to date (latest release {tag})"),
            Status::Available { tag, ahead } => {
                format!(
                    "update available: {tag} ({ahead} commit{} ahead of this build). Run `mu update`.",
                    if *ahead == 1 { "" } else { "s" }
                )
            }
            Status::Dev { sha } => {
                format!("this is a dev build ({sha}); not comparable with releases. `mu update --force` replaces it.")
            }
            Status::NoReleases => "no releases published yet".into(),
            Status::Unknown(why) => format!("could not check for updates: {why}"),
        }
    }
}

/// Short sha of the running build, from the compile-time `MU_GIT_SHA`.
fn installed_sha() -> &'static str {
    env!("MU_GIT_SHA")
}

fn is_dev_sha(sha: &str) -> bool {
    sha == "unknown" || sha.ends_with("-dirty") || sha.is_empty()
}

/// `install.sh --from-source` writes this when it built a tree with uncommitted changes. The sha alone
/// cannot say: build.rs does not rerun for an unstaged edit, so such a build carries a clean-looking sha.
fn dev_marker() -> std::path::PathBuf {
    paths::mu_home().join("dev-build")
}

fn is_dev_build(sha: &str) -> bool {
    is_dev_build_at(sha, &dev_marker())
}

fn is_dev_build_at(sha: &str, marker: &std::path::Path) -> bool {
    is_dev_sha(sha) || marker.exists()
}

/// Last `-`-separated part of `mu-YYYYMMDD-<sha>`.
fn tag_sha(tag: &str) -> Option<&str> {
    let mut parts = tag.split('-');
    let (prefix, date, s) = (parts.next()?, parts.next()?, parts.next()?);
    if prefix != "mu" || date.len() != 8 || parts.next().is_some() {
        return None;
    }
    (s.len() >= 7 && s.chars().all(|c| c.is_ascii_hexdigit())).then_some(s)
}

/// Whether `t` is a release tag: `mu-YYYYMMDD-` and 7 to 40 lowercase hex digits.
fn is_release_tag(t: &str) -> bool {
    let Some((date, sha)) = t.strip_prefix("mu-").and_then(|r| r.split_once('-')) else { return false };
    date.len() == 8
        && date.bytes().all(|b| b.is_ascii_digit())
        && (7..=40).contains(&sha.len())
        && sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Maps the compare API's `status` and `ahead_by` (installed...release) to a result.
fn classify(tag: &str, status: &str, ahead: u64, sha: &str) -> Status {
    match status {
        "ahead" => Status::Available { tag: tag.into(), ahead },
        "identical" | "behind" => Status::UpToDate { tag: tag.into() },
        _ => Status::Dev { sha: sha.into() },
    }
}

enum Api {
    Ok(serde_json::Value),
    NotFound,
    Err(String),
}

/// Runs `curl` and returns (HTTP status, body). HTTP errors are returned, not raised; network failures are errors.
fn curl(url: &str, accept: &str) -> Result<(u16, String)> {
    let o = Command::new("curl")
        .args([
            "-sSL",
            "--connect-timeout",
            "5",
            "--max-time",
            "20",
            "-H",
            accept,
            "-H",
            "X-GitHub-Api-Version: 2022-11-28",
            "-w",
            "\n%{http_code}",
            url,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| anyhow::anyhow!("curl unavailable: {e}"))?;
    let out = String::from_utf8_lossy(&o.stdout);
    let (body, code) = out.rsplit_once('\n').unwrap_or(("", &out));
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        bail!("{}", err.lines().next().unwrap_or("curl failed"));
    }
    Ok((code.trim().parse().unwrap_or(0), body.to_string()))
}

/// Public API first; on a 404 (which is also what a private fork looks like) or a rate limit
/// (anonymous requests share a small per-IP quota), retries through an authenticated `gh`. Without a
/// working `gh` the original answer stands.
fn api(path: &str) -> Api {
    let public = curl(&format!("https://api.github.com/{path}"), "Accept: application/vnd.github+json");
    api_from(public, || gh(&["api", path]))
}

fn api_from(public: Result<(u16, String)>, via_gh: impl FnOnce() -> Option<String>) -> Api {
    match public {
        Ok((200, body)) => parse(&body),
        Ok((404, _)) => via_gh().map_or(Api::NotFound, |body| parse(&body)),
        Ok((403 | 429, _)) => {
            via_gh().map_or_else(|| Api::Err("GitHub API rate limit reached".into()), |body| parse(&body))
        }
        Ok((code, _)) => Api::Err(format!("GitHub API returned HTTP {code}")),
        Err(e) => Api::Err(e.to_string()),
    }
}

fn parse(body: &str) -> Api {
    match serde_json::from_str(body) {
        Ok(v) => Api::Ok(v),
        Err(e) => Api::Err(format!("bad response from GitHub: {e}")),
    }
}

/// Stdout of a successful `gh` run; `None` when gh is missing, unauthenticated, or the request fails.
fn gh(args: &[&str]) -> Option<String> {
    let o = Command::new("gh").args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Latest release tag, for `mu update --force` on a dev build (whose sha cannot be compared).
fn latest_tag() -> Option<String> {
    match api(&format!("repos/{REPO}/releases/latest")) {
        Api::Ok(v) => v["tag_name"].as_str().filter(|t| !t.is_empty()).map(str::to_string),
        _ => None,
    }
}

/// Queries GitHub. Blocking; call from a thread or before the runtime starts.
pub fn check() -> Status {
    let sha = installed_sha();
    if is_dev_build(sha) {
        return Status::Dev { sha: sha.into() };
    }
    let tag = match api(&format!("repos/{REPO}/releases/latest")) {
        Api::Ok(v) => v["tag_name"].as_str().unwrap_or_default().to_string(),
        // A repo with no releases and a private fork both answer 404; the repo itself tells them apart.
        Api::NotFound => {
            return match api(&format!("repos/{REPO}")) {
                Api::Ok(_) => Status::NoReleases,
                Api::NotFound => {
                    Status::Unknown("repo is private or missing; authenticate gh (`gh auth login`)".into())
                }
                Api::Err(e) => Status::Unknown(e),
            };
        }
        Api::Err(e) => return Status::Unknown(e),
    };
    if tag.is_empty() {
        return Status::NoReleases;
    }
    let Some(rsha) = tag_sha(&tag) else {
        return Status::Unknown(format!("unrecognised release tag {tag}"));
    };
    match api(&format!("repos/{REPO}/compare/{sha}...{rsha}?per_page=1")) {
        Api::Ok(v) => classify(&tag, v["status"].as_str().unwrap_or(""), v["ahead_by"].as_u64().unwrap_or(0), sha),
        // An unknown sha (a local build never pushed) or unrelated history is a 404, not a network error.
        Api::NotFound => Status::Dev { sha: sha.into() },
        Api::Err(e) => Status::Unknown(e),
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn cache_path() -> std::path::PathBuf {
    paths::mu_home().join("update-check")
}

/// Cache line: `<unix>\t<sha of running build>\t<tag or ->\t<ahead>`; only available updates are stored.
fn parse_cache(s: &str, sha: &str, at: u64) -> Option<Option<(String, u64)>> {
    let mut f = s.trim().split('\t');
    let ts: u64 = f.next()?.parse().ok()?;
    if f.next()? != sha || at.saturating_sub(ts) > CACHE_TTL_SECS {
        return None;
    }
    let tag = f.next()?;
    let ahead: u64 = f.next()?.parse().ok()?;
    Some((tag != "-").then(|| (tag.to_string(), ahead)))
}

/// The cached or freshly checked notice text, or `None` when up to date, unreachable, or a dev build.
/// Blocking.
pub fn startup_notice() -> Option<String> {
    let sha = installed_sha();
    if is_dev_build(sha) {
        return None;
    }
    let cached = std::fs::read_to_string(cache_path()).ok().and_then(|s| parse_cache(&s, sha, now()));
    let avail = match cached {
        Some(a) => a,
        None => match check() {
            Status::Available { tag, ahead } => Some((tag, ahead)),
            Status::UpToDate { .. } | Status::NoReleases => None,
            Status::Dev { .. } => return None,
            Status::Unknown(_) => {
                // Back off for an hour instead of retrying on every start.
                let _ = std::fs::create_dir_all(paths::mu_home());
                let ts = now().saturating_sub(CACHE_TTL_SECS.saturating_sub(3600));
                let _ = std::fs::write(cache_path(), format!("{ts}\t{sha}\t-\t0\n"));
                return None;
            }
        },
    };
    let (tag, ahead) = avail.clone().unwrap_or(("-".into(), 0));
    let _ = std::fs::create_dir_all(paths::mu_home());
    let _ = std::fs::write(cache_path(), format!("{}\t{sha}\t{tag}\t{ahead}\n", now()));
    avail.map(|(tag, ahead)| Status::Available { tag, ahead }.describe())
}

/// The upstream tools `mu` installs next to itself, with the script that fetches each at a pin.
const UPSTREAM: [(&str, &str); 2] =
    [("omp", include_str!("../scripts/fetch-omp.sh")), ("pi", include_str!("../scripts/fetch-pi.sh"))];
const UPSTREAM_PINS: &str = include_str!("../upstream.toml");

/// The version `upstream.toml` pins for `tool`.
fn pinned_in(toml: &str, tool: &str) -> Option<String> {
    let prefix = format!("{tool} = \"");
    toml.lines().find_map(|l| l.trim().strip_prefix(&prefix)?.split('"').next().map(str::to_string))
}

fn upstream_path(tool: &str) -> std::path::PathBuf {
    paths::mu_home().join("bin").join(tool)
}

/// `omp --version` prints `omp/<ver>`; `pi --version` prints `<ver>`.
fn parse_tool_version(out: &str) -> Option<String> {
    let v = out.lines().next()?.trim();
    let v = v.strip_prefix("omp/").unwrap_or(v);
    (!v.is_empty()).then(|| v.to_string())
}

/// Runs `<bin> --version`, killing it after a few seconds.
fn probe_version(bin: &std::path::Path) -> Option<String> {
    let mut child = Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut out, &mut s);
        s
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            _ => return None,
        }
    }
    parse_tool_version(&reader.join().ok()?)
}

/// One installed-or-not upstream tool against its pin.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Upstream {
    tool: &'static str,
    path: std::path::PathBuf,
    installed: bool,
    version: Option<String>,
    pinned: Option<String>,
}

impl Upstream {
    /// Installed and not at the pin (an installed binary whose version cannot be read is behind too).
    fn stale(&self) -> bool {
        self.installed && self.version != self.pinned
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "installed": self.installed,
            "path": self.path,
            "version": self.version,
            "pinned": self.pinned,
            "stale": self.stale(),
        })
    }

    fn behind_line(&self) -> Option<String> {
        self.stale().then(|| {
            format!(
                "{} {} is not at its pin {}; run `mu update --upstream {}`.",
                self.tool,
                self.version.as_deref().unwrap_or("(version unreadable)"),
                self.pinned.as_deref().unwrap_or("?"),
                self.tool
            )
        })
    }
}

fn upstream_status() -> Vec<Upstream> {
    UPSTREAM
        .iter()
        .map(|(tool, _)| {
            let path = upstream_path(tool);
            let installed = path.is_file();
            Upstream {
                tool,
                version: installed.then(|| probe_version(&path)).flatten(),
                installed,
                pinned: pinned_in(UPSTREAM_PINS, tool),
                path,
            }
        })
        .collect()
}

/// `mu-gateway status` for one backend, or `null` when the gateway is not installed or says nothing.
fn gateway_status(backend: &str) -> serde_json::Value {
    let exe = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("mu-gateway")));
    let bin = exe.filter(|p| p.is_file()).unwrap_or_else(|| paths::mu_home().join("bin").join("mu-gateway"));
    Command::new(bin)
        .args(["--backend", backend, "status"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice(&o.stdout).ok())
        .unwrap_or(serde_json::Value::Null)
}

fn update_json(st: &Status) -> serde_json::Value {
    use serde_json::json;
    match st {
        Status::UpToDate { tag } => json!({"status": "up_to_date", "tag": tag}),
        Status::Available { tag, ahead } => json!({"status": "available", "tag": tag, "ahead": ahead}),
        Status::Dev { sha } => json!({"status": "dev", "sha": sha}),
        Status::NoReleases => json!({"status": "no_releases"}),
        Status::Unknown(why) => json!({"status": "unknown", "reason": why}),
    }
}

/// The `mu update --check --json` object.
fn status_json(st: &Status, upstream: &[Upstream], gateway: serde_json::Value) -> serde_json::Value {
    let tools: serde_json::Map<String, serde_json::Value> =
        upstream.iter().map(|u| (u.tool.to_string(), u.to_json())).collect();
    serde_json::json!({
        "version": env!("MU_VERSION"),
        "sha": installed_sha(),
        "dev": is_dev_build(installed_sha()),
        "wire": mu_base::wire::WIRE,
        "min_wire": mu_base::wire::MIN_WIRE,
        "update": update_json(st),
        "upstream": tools,
        "gateway": gateway,
    })
}

/// `mu update --upstream [TOOL]`: brings installed upstream tools (or the named one) to the pins this build
/// embeds, checksum-verified by the same scripts the installer runs.
fn run_upstream(which: Option<&str>) -> Result<i32> {
    let tools: Vec<_> = match which {
        Some(t) => {
            let Some(entry) = UPSTREAM.iter().find(|(n, _)| *n == t) else {
                bail!("unknown upstream tool {t}; use omp or pi")
            };
            vec![*entry]
        }
        None => UPSTREAM.iter().filter(|(n, _)| upstream_path(n).is_file()).copied().collect(),
    };
    if tools.is_empty() {
        bail!(
            "no upstream tool installed in {}; name one: `mu update --upstream omp|pi`",
            paths::mu_home().join("bin").display()
        );
    }
    let mut code = 0;
    for (tool, script) in tools {
        let path = upstream_path(tool);
        let pin =
            pinned_in(UPSTREAM_PINS, tool).ok_or_else(|| anyhow::anyhow!("upstream.toml has no pin for {tool}"))?;
        let before = path.is_file().then(|| probe_version(&path)).flatten();
        if before.as_deref() == Some(pin.as_str()) {
            println!("{tool} is at its pin {pin}");
            continue;
        }
        let mut child = Command::new("bash").args(["-s", "--", &pin]).arg(&path).stdin(Stdio::piped()).spawn()?;
        {
            use std::io::Write;
            child.stdin.take().expect("piped").write_all(script.as_bytes())?;
        }
        if child.wait()?.success() {
            println!("{tool}: {} -> {pin}", before.as_deref().unwrap_or("not installed"));
        } else {
            eprintln!("{tool}: update to {pin} failed");
            code = 1;
        }
    }
    if code == 0 {
        println!(
            "A running mu-gateway restarts on the new binary once its clients are idle, or on the next `mu-gateway endpoint` with no other client."
        );
    }
    Ok(code)
}

/// `mu update [--check [--json]] [--force] [--tag T] [--upstream [TOOL]]`.
pub fn run(
    check_only: bool,
    force: bool,
    tag: Option<String>,
    json: bool,
    upstream: Option<Option<String>>,
) -> Result<i32> {
    if let Some(which) = upstream {
        return run_upstream(which.as_deref());
    }
    if let Some(t) = tag.as_deref().filter(|t| !is_release_tag(t)) {
        bail!("not a mu release tag: {t}");
    }
    let st = check();
    if check_only {
        let tools = upstream_status();
        if json {
            let gateway = serde_json::json!({"omp": gateway_status("omp"), "pi": gateway_status("pi")});
            let mut status = status_json(&st, &tools, gateway);
            status["runtimes"] = runtimes::check();
            println!("{status}");
            // Status consumers discard stdout on failure. Runtime results are independent of GitHub.
            if status["runtimes"].as_object().is_some_and(|tools| !tools.is_empty()) {
                return Ok(0);
            }
        } else {
            println!("{}", st.describe());
            for line in tools.iter().filter_map(Upstream::behind_line) {
                println!("{line}");
            }
        }
        return Ok(i32::from(matches!(st, Status::Unknown(_))));
    }
    println!("{}", st.describe());
    match (&st, &tag) {
        (Status::UpToDate { .. } | Status::NoReleases, None) => return Ok(0),
        (Status::Unknown(_), _) => bail!("not updating: cannot reach the release repo"),
        (Status::Dev { .. }, _) if !force => bail!("not updating a dev build; pass --force to replace it"),
        _ => {}
    }
    // The installer comes from the release tag being installed, never from `main`: it matches
    // that release's layout and checksums, and nothing unreleased can run.
    let target = match (&tag, &st) {
        (Some(t), _) => t.clone(),
        (None, Status::Available { tag, .. }) => tag.clone(),
        // A dev build's sha cannot be classified against releases, so --force resolves the tag here.
        (None, Status::Dev { .. }) if force => {
            latest_tag().ok_or_else(|| anyhow::anyhow!("not updating: could not resolve the latest release tag"))?
        }
        _ => bail!("not updating: no release tag to install"),
    };
    let url = format!("https://raw.githubusercontent.com/{REPO}/{target}/scripts/install.sh");
    let script = match curl(&url, "Accept: text/plain")? {
        (200, body) if !body.is_empty() => body,
        (404, _) => gh(&[
            "api",
            &format!("repos/{REPO}/contents/scripts/install.sh?ref={target}"),
            "-H",
            "Accept: application/vnd.github.raw",
        ])
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!("could not fetch install.sh: HTTP 404 (a private fork needs an authenticated gh)")
        })?,
        (code, _) => bail!("could not fetch install.sh: HTTP {code}"),
    };
    let mut cmd = Command::new("bash");
    cmd.args(["-s", "--"]);
    cmd.args(["--tag", &target]);
    let mut child = cmd.stdin(Stdio::piped()).spawn()?;
    {
        use std::io::Write;
        let mut stdin = child.stdin.take().expect("piped");
        stdin.write_all(script.as_bytes())?;
        stdin.write_all(b"\n")?;
    }
    let status = child.wait()?;
    let _ = std::fs::remove_file(cache_path());
    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limited_public_api_retries_through_gh() {
        for code in [403, 429] {
            let got = api_from(Ok((code, String::new())), || Some(r#"{"tag_name":"t"}"#.into()));
            assert!(matches!(got, Api::Ok(v) if v["tag_name"] == "t"), "{code}");
        }
    }

    #[test]
    fn rate_limit_without_gh_is_reported() {
        let got = api_from(Ok((429, String::new())), || None);
        assert!(matches!(got, Api::Err(e) if e == "GitHub API rate limit reached"));
    }

    #[test]
    fn gh_is_not_tried_after_success() {
        let got = api_from(Ok((200, "{}".into())), || panic!("gh must not run"));
        assert!(matches!(got, Api::Ok(_)));
    }

    #[test]
    fn tag_sha_parses_release_tags() {
        assert_eq!(tag_sha("mu-20261026-799ca34"), Some("799ca34"));
        assert_eq!(tag_sha("mu-20261026"), None);
        assert_eq!(tag_sha("v1"), None);
    }

    #[test]
    fn release_tags_are_checked_by_shape() {
        assert!(is_release_tag("mu-20261026-799ca34"));
        assert!(is_release_tag(&format!("mu-20261026-{}", "a".repeat(40))));
        for bad in [
            "mu-20261026-799ca3",
            "mu-20261026-799ca34x",
            "mu-20261026-799CA34",
            "mu-2026102-799ca34",
            "mu-2026102a-799ca34",
            "mu-20261026-799ca34-1",
            "mu-20261026-",
            "mu-20261026",
            "v1",
            "../mu-20261026-799ca34",
            "",
        ] {
            assert!(!is_release_tag(bad), "{bad:?}");
        }
    }

    #[test]
    fn classify_maps_compare_status() {
        let t = "mu-20261026-799ca34";
        assert_eq!(classify(t, "ahead", 3, "abc"), Status::Available { tag: t.into(), ahead: 3 });
        assert_eq!(classify(t, "identical", 0, "abc"), Status::UpToDate { tag: t.into() });
        assert_eq!(classify(t, "behind", 2, "abc"), Status::UpToDate { tag: t.into() });
        assert_eq!(classify(t, "diverged", 1, "abc"), Status::Dev { sha: "abc".into() });
    }

    #[test]
    fn dev_shas() {
        assert!(is_dev_sha("unknown"));
        assert!(is_dev_sha("abc123-dirty"));
        assert!(!is_dev_sha("799ca34873a1"));
    }

    #[test]
    fn marker_makes_a_clean_sha_a_dev_build() {
        let dir = mu_testutil::tmp();
        let marker = dir.join("dev-build");
        assert!(!is_dev_build_at("799ca34873a1", &marker));
        std::fs::write(&marker, "799ca34873a1\n").unwrap();
        assert!(is_dev_build_at("799ca34873a1", &marker));
    }

    #[test]
    fn cache_respects_ttl_and_sha() {
        let line = "1000\tabc\tmu-1-abcdef0\t2\n";
        assert_eq!(parse_cache(line, "abc", 1500), Some(Some(("mu-1-abcdef0".into(), 2))));
        assert_eq!(parse_cache(line, "other", 1500), None);
        assert_eq!(parse_cache(line, "abc", 1000 + CACHE_TTL_SECS + 1), None);
        assert_eq!(parse_cache("1000\tabc\t-\t0\n", "abc", 1500), Some(None));
        assert_eq!(parse_cache("junk", "abc", 1500), None);
    }

    const PINS: &str = "# c\nomp = \"19.4.5\"\n# c\npi = \"1.8.0\"\n";

    fn tool(version: Option<&str>, installed: bool) -> Upstream {
        Upstream {
            tool: "omp",
            path: "/h/bin/omp".into(),
            installed,
            version: version.map(Into::into),
            pinned: pinned_in(PINS, "omp"),
        }
    }

    #[test]
    fn pins_are_read_from_upstream_toml() {
        assert_eq!(pinned_in(PINS, "omp").as_deref(), Some("19.4.5"));
        assert_eq!(pinned_in(PINS, "pi").as_deref(), Some("1.8.0"));
        assert_eq!(pinned_in(PINS, "other"), None);
        for t in ["omp", "pi"] {
            assert!(pinned_in(UPSTREAM_PINS, t).is_some(), "embedded upstream.toml pins {t}");
        }
    }

    #[test]
    fn tool_versions_parse_both_formats() {
        assert_eq!(parse_tool_version("omp/19.4.5\n").as_deref(), Some("19.4.5"));
        assert_eq!(parse_tool_version("1.8.0\n").as_deref(), Some("1.8.0"));
        assert_eq!(parse_tool_version("\n"), None);
    }

    #[test]
    fn staleness_compares_the_installed_version_with_the_pin() {
        assert!(!tool(Some("19.4.5"), true).stale());
        assert!(tool(Some("19.4.0"), true).stale());
        assert!(tool(None, true).stale(), "an unreadable installed binary is behind");
        assert!(!tool(None, false).stale(), "not installed is not stale");
        assert!(tool(Some("19.4.0"), true).behind_line().unwrap().contains("mu update --upstream omp"));
        assert_eq!(tool(Some("19.4.5"), true).behind_line(), None);
    }

    #[test]
    fn check_json_has_the_documented_shape() {
        let st = Status::Available { tag: "mu-20261026-799ca34".into(), ahead: 2 };
        let gw = serde_json::json!({"omp": {"running": true, "stale": true}, "pi": null});
        let v = status_json(&st, &[tool(Some("19.4.0"), true)], gw.clone());
        assert_eq!(v["wire"], mu_base::wire::WIRE);
        assert_eq!(v["min_wire"], mu_base::wire::MIN_WIRE);
        assert!(v["version"].is_string() && v["sha"].is_string() && v["dev"].is_boolean());
        assert_eq!(v["update"], serde_json::json!({"status": "available", "tag": "mu-20261026-799ca34", "ahead": 2}));
        assert_eq!(
            v["upstream"]["omp"],
            serde_json::json!({
                "installed": true, "path": "/h/bin/omp", "version": "19.4.0", "pinned": "19.4.5", "stale": true,
            })
        );
        assert_eq!(v["gateway"], gw);
        let missing = status_json(&Status::Dev { sha: "abc".into() }, &[tool(None, false)], serde_json::Value::Null);
        assert_eq!(missing["update"], serde_json::json!({"status": "dev", "sha": "abc"}));
        assert_eq!(missing["upstream"]["omp"]["installed"], false);
        assert_eq!(missing["upstream"]["omp"]["stale"], false);
        assert_eq!(update_json(&Status::UpToDate { tag: "t".into() })["status"], "up_to_date");
        assert_eq!(update_json(&Status::Unknown("x".into())), serde_json::json!({"status": "unknown", "reason": "x"}));
    }

    #[test]
    fn describe_pluralises() {
        let s = Status::Available { tag: "t".into(), ahead: 1 }.describe();
        assert!(s.contains("1 commit ahead"));
    }

    #[test]
    fn failure_backoff_entry_is_fresh_for_one_hour_only() {
        let sha = "abcdef1";
        let at = 1_000_000;
        let ts = at - (CACHE_TTL_SECS - 3600);
        let line = format!("{ts}\t{sha}\t-\t0\n");
        assert_eq!(parse_cache(&line, sha, at), Some(None));
        assert_eq!(parse_cache(&line, sha, at + 3601), None);
    }
}
