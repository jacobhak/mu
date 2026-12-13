//! Keeps recognisable secrets out of what mu stores and sends: tool results, user messages, plugin
//! context and spilled output pass through `redact` before they reach the session file, memory,
//! subagent results or the provider. This guards against a careless model printing a key; it is no
//! boundary, since anything with bash can encode or relocate a value before mu sees it.
//!
//! Known values (secret-named environment variables, `.env*` files in the working directory) are
//! matched exactly; unknown ones only by unambiguous key formats. Nothing heuristic, so no false
//! positives on hashes or ids.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Env,
    DotEnv,
    Shape,
    Stored,
    Prompted,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
pub struct Hit {
    pub(crate) label: String,
    pub source: Source,
}

impl Hit {
    pub fn placeholder(&self) -> String {
        format!("[REDACTED:{}]", self.label)
    }
}

pub struct Redacted {
    pub text: String,
    /// Distinct secrets replaced, in order of first appearance.
    pub hits: Vec<Hit>,
}

#[derive(Clone, Debug)]
struct Known {
    value: String,
    hit: Hit,
}

/// `[secrets] env`: extra variables whose values count as secrets, whatever their name.
static EXTRA_ENV: OnceLock<Vec<String>> = OnceLock::new();
static ENV: OnceLock<Vec<Known>> = OnceLock::new();
/// Per working directory: when it was last checked, the files seen then and their values.
type DotEnvCache = HashMap<PathBuf, (Instant, Vec<(PathBuf, Option<SystemTime>, u64)>, Vec<Known>)>;
static DOTENV: Mutex<Option<DotEnvCache>> = Mutex::new(None);
/// A spill redacts every chunk; the directory is listed again at most this often.
const DOTENV_RECHECK: Duration = Duration::from_secs(2);
/// Placeholders handed out in this process; `guard` refuses to write them back.
static EMITTED: Mutex<BTreeSet<Hit>> = Mutex::new(BTreeSet::new());
/// Provider API keys mu stores or resolves, registered under the provider's variable name.
static STORED: Mutex<Vec<Known>> = Mutex::new(Vec::new());
/// Secret-named variables exported inside the shell after the process environment was read.
static EXPORTED: Mutex<Vec<Known>> = Mutex::new(Vec::new());

/// Adds the shell's exported variables that `ENV` has not seen: a value exported by a command is
/// redacted from then on, under the same rules as the process environment (name, value shape, `[secrets] env`).
pub fn register_exported(vars: impl Iterator<Item = (String, String)>) {
    let known = known_from(vars, Source::Env, extra_env());
    if known.is_empty() {
        return;
    }
    if let Ok(mut s) = EXPORTED.lock() {
        for k in known {
            if !s.iter().any(|e| e.value == k.value) {
                s.push(k);
            }
        }
    }
}

fn exported() -> Vec<Known> {
    EXPORTED.lock().map(|s| s.clone()).unwrap_or_default()
}

/// Exact byte matching before decoding, terminal cleanup, truncation or spooling. The matcher
/// belongs to the command; a withheld prefix is represented by its length, not another copy.
pub struct PromptedRedactor {
    secret: mu_common::secret::Secret,
    hit: Hit,
    replacement: String,
    emitted: bool,
    prefix: Vec<usize>,
    pending: usize,
}

impl PromptedRedactor {
    pub fn new(label: String, secret: mu_common::secret::Secret) -> Option<Self> {
        let bytes = secret.expose().as_bytes();
        if bytes.is_empty() {
            return None;
        }
        // For each prefix, record its longest proper suffix that is also a prefix (KMP).
        let mut prefix = vec![0; bytes.len()];
        let mut n = 0;
        for i in 1..bytes.len() {
            while n > 0 && bytes[i] != bytes[n] {
                n = prefix[n - 1];
            }
            if bytes[i] == bytes[n] {
                n += 1;
            }
            prefix[i] = n;
        }
        let hit = Hit { label, source: Source::Prompted };
        Some(Self { secret, replacement: hit.placeholder(), hit, emitted: false, prefix, pending: 0 })
    }

    pub fn push(&mut self, input: &[u8]) -> Vec<u8> {
        let mut output = Vec::with_capacity(input.len());
        for &b in input {
            let secret = self.secret.expose().as_bytes();
            while self.pending > 0 && b != secret[self.pending] {
                let keep = self.prefix[self.pending - 1];
                output.extend_from_slice(&secret[..self.pending - keep]);
                self.pending = keep;
            }
            if b == secret[self.pending] {
                self.pending += 1;
                if self.pending == secret.len() {
                    self.pending = 0;
                    output.extend_from_slice(self.replacement());
                }
            } else {
                output.push(b);
            }
        }
        output
    }

    pub fn finish(&mut self) -> &[u8] {
        // EOF, cancellation and abandoned drains can all leave a secret partly read.
        if std::mem::take(&mut self.pending) == 0 { b"" } else { self.replacement() }
    }

    fn replacement(&mut self) -> &[u8] {
        if !std::mem::replace(&mut self.emitted, true)
            && let Ok(mut e) = EMITTED.lock()
        {
            e.insert(self.hit.clone());
        }
        self.replacement.as_bytes()
    }
}

/// Redacts `value` (a provider key) from now on as `[REDACTED:<label>]`. Values under 8 bytes are
/// ignored: they would match ordinary text.
pub fn register_stored(label: &str, value: &str) {
    let value = value.trim();
    if value.len() < 8 {
        return;
    }
    if let Ok(mut s) = STORED.lock()
        && !s.iter().any(|k| k.value == value)
    {
        s.push(Known { value: value.to_string(), hit: Hit { label: label.to_string(), source: Source::Stored } });
    }
}

static REFRESH_STORED: OnceLock<fn()> = OnceLock::new();

/// Sets the function `redact` calls first to bring `register_stored` up to date; the auth store
/// sits above this module, so it cannot be called directly.
pub fn set_stored_refresh(f: fn()) -> Result<(), String> {
    REFRESH_STORED.set(f).map_err(|_| "the stored-key refresh was already set".to_string())
}

fn refresh_stored() {
    if let Some(f) = REFRESH_STORED.get() {
        f();
    }
}

/// `[secrets]` from config. Unconfigured (tests, early errors) means no extra variables. Setting the
/// same list again is fine (each ACP session loads the config); a different one is an error.
pub fn configure(extra_env: Vec<String>) -> Result<(), String> {
    match EXTRA_ENV.set(extra_env) {
        Ok(()) => Ok(()),
        Err(again) if EXTRA_ENV.get() == Some(&again) => Ok(()),
        Err(_) => Err("[secrets] env changed since mu started; restart mu to apply it".into()),
    }
}

fn extra_env() -> &'static [String] {
    EXTRA_ENV.get().map(Vec::as_slice).unwrap_or_default()
}

pub fn redact(text: &str, cwd: &Path) -> Redacted {
    if text.is_empty() {
        return Redacted { text: String::new(), hits: Vec::new() };
    }
    let env = ENV.get_or_init(|| known_from(std::env::vars(), Source::Env, extra_env()));
    let dot = dotenv_for(cwd);
    refresh_stored();
    let stored = STORED.lock().map(|s| s.clone()).unwrap_or_default();
    let exported = exported();
    let r = apply(text, env.iter().chain(dot.iter()).chain(stored.iter()).chain(exported.iter()));
    if !r.hits.is_empty()
        && let Ok(mut e) = EMITTED.lock()
    {
        e.extend(r.hits.iter().cloned());
    }
    r
}

/// `text` with environment and stored keys (and recognisable key formats) replaced; for text
/// that did not come from a tool, such as a provider's error body.
pub fn redact_keys(text: &str) -> String {
    let env = ENV.get_or_init(|| known_from(std::env::vars(), Source::Env, extra_env()));
    refresh_stored();
    let stored = STORED.lock().map(|s| s.clone()).unwrap_or_default();
    let exported = exported();
    apply(text, env.iter().chain(stored.iter()).chain(exported.iter())).text
}

/// Every string in `v`, in place. Returns the distinct hits.
pub fn redact_json(v: &mut serde_json::Value, cwd: &Path) -> Vec<Hit> {
    let mut hits = Vec::new();
    walk_json(v, &mut |s| {
        let r = redact(s, cwd);
        if !r.hits.is_empty() {
            *s = r.text;
            merge(&mut hits, r.hits);
        }
    });
    hits
}

fn walk_json(v: &mut serde_json::Value, f: &mut dyn FnMut(&mut String)) {
    match v {
        serde_json::Value::String(s) => f(s),
        serde_json::Value::Array(a) => a.iter_mut().for_each(|x| walk_json(x, f)),
        serde_json::Value::Object(o) => o.values_mut().for_each(|x| walk_json(x, f)),
        _ => {}
    }
}

pub fn merge(into: &mut Vec<Hit>, more: Vec<Hit>) {
    for h in more {
        if !into.contains(&h) {
            into.push(h);
        }
    }
}

/// The note appended to a tool result that had secrets replaced, so the model knows what the
/// placeholders are and how to use the values without seeing them.
pub fn feedback(hits: &[Hit]) -> String {
    let list: Vec<String> = hits
        .iter()
        .map(|h| match h.source {
            Source::Env => format!("{} (environment variable)", h.placeholder()),
            Source::DotEnv => format!("{} (from a .env file)", h.placeholder()),
            Source::Shape => format!("{} (recognised key format)", h.placeholder()),
            Source::Stored => format!("{} (an API key stored by mu)", h.placeholder()),
            Source::Prompted => format!("{} (supplied for one command only)", h.placeholder()),
        })
        .collect();
    let mut s = format!(
        "[mu: secrets in this output were replaced before you saw them: {}. The values are not shown to you and are not stored.",
        list.join(", ")
    );
    if let Some(h) = hits.iter().find(|h| h.source == Source::Env) {
        s.push_str(&format!(" Refer to environment variables by name in commands (\"${}\").", h.label));
    }
    s.push_str(" Do not try to print the values, and never write a placeholder into a file or command.]");
    s
}

/// Placeholders this process handed out that appear in `text`.
pub(crate) fn placeholders_in(text: &str) -> Vec<Hit> {
    if !text.contains("[REDACTED:") {
        return Vec::new();
    }
    let Ok(e) = EMITTED.lock() else { return Vec::new() };
    e.iter().filter(|h| text.contains(&h.placeholder())).cloned().collect()
}

/// Refuses a `bash`, `edit` or `write` call that would write a placeholder where the secret was:
/// the placeholder is not the value, so the file or command would silently change.
pub fn guard(tool: &str, args: &serde_json::Value) -> Result<(), String> {
    if !matches!(tool, "bash" | "edit" | "write") {
        return Ok(());
    }
    let hits = placeholders_in(&args.to_string());
    let Some(first) = hits.first() else { return Ok(()) };
    let names: Vec<String> = hits.iter().map(Hit::placeholder).collect();
    let mut msg = format!(
        "{} {} a placeholder mu put in place of a secret, not the secret itself; this call would write the placeholder.",
        names.join(", "),
        if hits.len() == 1 { "is" } else { "are" }
    );
    if tool == "bash" && first.source == Source::Env {
        msg.push_str(&format!(" Use the environment variable instead: \"${}\".", first.label));
    } else {
        msg.push_str(
            " Leave the lines that hold it unchanged; if the value itself has to change, ask the user to do it.",
        );
    }
    Err(msg)
}

fn apply<'a>(text: &str, known: impl Iterator<Item = &'a Known>) -> Redacted {
    let mut known: Vec<&Known> = known.collect();
    // Longest first, so a value that contains another is replaced whole.
    known.sort_by_key(|k| std::cmp::Reverse(k.value.len()));
    let mut out = text.to_string();
    let mut hits = Vec::new();
    for k in known {
        if out.contains(&k.value) {
            out = out.replace(&k.value, &k.hit.placeholder());
            merge(&mut hits, vec![k.hit.clone()]);
        }
    }
    let (out, shaped) = shapes(&out);
    merge(&mut hits, shaped);
    Redacted { text: out, hits }
}

fn known_from(vars: impl Iterator<Item = (String, String)>, source: Source, extra: &[String]) -> Vec<Known> {
    let mut out: Vec<Known> = Vec::new();
    let mut add = |value: &str, label: String| {
        if !out.iter().any(|k| k.value == value) {
            out.push(Known { value: value.to_string(), hit: Hit { label, source } });
        }
    };
    for (name, value) in vars {
        let value = value.trim();
        let listed = extra.iter().any(|e| e == &name) && value.len() >= 4;
        if listed || (secret_name(&name) && secret_value(value)) {
            add(value, name.clone());
        }
        if let Some(pw) = url_password(value).filter(|p| secret_value(p)) {
            add(pw, format!("{name}:password"));
        }
    }
    out
}

/// A variable whose name says it holds a secret (`*_API_KEY`, `*_TOKEN`, `DB_PASSWORD`, …) and not
/// something about one (`*_KEY_PATH`, `*_KEY_ID`, `SSH_AUTH_SOCK`).
fn secret_name(name: &str) -> bool {
    const YES: &[&str] = &[
        "KEY",
        "KEYS",
        "APIKEY",
        "SECRET",
        "SECRETS",
        "TOKEN",
        "TOKENS",
        "PASSWORD",
        "PASSWD",
        "PASS",
        "PAT",
        "CREDENTIAL",
        "CREDENTIALS",
    ];
    const NO: &[&str] = &[
        "PATH", "FILE", "DIR", "SOCK", "SOCKET", "ID", "URL", "URI", "HOST", "PORT", "USER", "USERNAME", "NAME",
        "TYPE", "MODE", "ENDPOINT", "REGION",
    ];
    let up = name.to_ascii_uppercase();
    let segs: Vec<&str> = up.split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| !s.is_empty()).collect();
    segs.iter().any(|s| YES.contains(s)) && !segs.iter().any(|s| NO.contains(s))
}

/// Long enough and varied enough to be a credential rather than a word, flag or path.
fn secret_value(v: &str) -> bool {
    if v.len() < 8 || v.starts_with('/') || v.starts_with('~') || v.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let classes = [
        v.bytes().any(|b| b.is_ascii_lowercase()),
        v.bytes().any(|b| b.is_ascii_uppercase()),
        v.bytes().any(|b| b.is_ascii_digit()),
        v.bytes().any(|b| !b.is_ascii_alphanumeric()),
    ];
    classes.iter().filter(|c| **c).count() >= 2 || v.len() >= 20
}

/// The password in `scheme://user:password@host…`.
fn url_password(v: &str) -> Option<&str> {
    let rest = &v[v.find("://")? + 3..];
    let auth = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    let creds = &auth[..auth.rfind('@')?];
    let pw = &creds[creds.find(':')? + 1..];
    (!pw.is_empty()).then_some(pw)
}

/// Every directory `redact` has been asked about: a session that switched directory still masks
/// the old one's `.env` values.
static DIRS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn dotenv_for(cwd: &Path) -> Vec<Known> {
    let dirs = match DIRS.lock() {
        Ok(mut d) => {
            if !d.iter().any(|p| p == cwd) {
                d.push(cwd.to_path_buf());
            }
            d.clone()
        }
        Err(_) => vec![cwd.to_path_buf()],
    };
    let mut out: Vec<Known> = Vec::new();
    for d in &dirs {
        for k in dotenv_within(d, DOTENV_RECHECK) {
            if !out.iter().any(|o| o.value == k.value) {
                out.push(k);
            }
        }
    }
    out
}

fn dotenv_within(cwd: &Path, recheck: Duration) -> Vec<Known> {
    let Ok(mut guard) = DOTENV.lock() else { return Vec::new() };
    let cache = guard.get_or_insert_with(HashMap::new);
    if let Some((at, _, known)) = cache.get(cwd)
        && at.elapsed() < recheck
    {
        return known.clone();
    }
    let files = dotenv_files(cwd);
    if let Some((at, seen, known)) = cache.get_mut(cwd)
        && *seen == files
    {
        *at = Instant::now();
        return known.clone();
    }
    let mut vars = Vec::new();
    for (path, ..) in &files {
        if let Ok(s) = std::fs::read_to_string(path) {
            vars.extend(parse_dotenv(&s));
        }
    }
    let extra = extra_env();
    let known = known_from(vars.into_iter(), Source::DotEnv, extra);
    cache.insert(cwd.to_path_buf(), (Instant::now(), files, known.clone()));
    known
}

/// `.env` and `.env.*` in `cwd`, except templates, with what tells a change apart.
fn dotenv_files(cwd: &Path) -> Vec<(PathBuf, Option<SystemTime>, u64)> {
    const TEMPLATES: &[&str] = &["example", "sample", "template", "dist", "defaults"];
    let Ok(rd) = std::fs::read_dir(cwd) else { return Vec::new() };
    let mut out: Vec<_> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ok = name == ".env"
                || name.strip_prefix(".env.").is_some_and(|rest| !TEMPLATES.iter().any(|t| rest.ends_with(t)));
            let md = e.metadata().ok().filter(|m| m.is_file())?;
            ok.then(|| (e.path(), md.modified().ok(), md.len()))
        })
        .collect();
    out.sort();
    out
}

fn parse_dotenv(s: &str) -> Vec<(String, String)> {
    s.lines()
        .filter_map(|l| {
            let l = l.trim();
            let l = l.strip_prefix("export ").unwrap_or(l);
            if l.starts_with('#') {
                return None;
            }
            let (k, v) = l.split_once('=')?;
            let v = v.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|x| x.strip_suffix('"'))
                .or_else(|| v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
                .unwrap_or(v);
            Some((k.trim().to_string(), v.to_string()))
        })
        .collect()
}

struct Shape {
    prefix: &'static str,
    label: &'static str,
    body: fn(u8) -> bool,
    min: usize,
    max: usize,
}

fn alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}
fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}
fn keyish(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}
fn upper_digit(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit()
}

/// Formats that are keys wherever they appear. Earlier entries win (`sk-ant-` before `sk-`).
const SHAPES: &[Shape] = &[
    Shape { prefix: "github_pat_", label: "github-token", body: word, min: 22, max: 255 },
    Shape { prefix: "ghp_", label: "github-token", body: alnum, min: 36, max: 255 },
    Shape { prefix: "gho_", label: "github-token", body: alnum, min: 36, max: 255 },
    Shape { prefix: "ghu_", label: "github-token", body: alnum, min: 36, max: 255 },
    Shape { prefix: "ghs_", label: "github-token", body: alnum, min: 36, max: 255 },
    Shape { prefix: "ghr_", label: "github-token", body: alnum, min: 36, max: 255 },
    Shape { prefix: "sk-ant-", label: "anthropic-key", body: keyish, min: 20, max: 400 },
    Shape { prefix: "sk-", label: "openai-key", body: keyish, min: 20, max: 400 },
    Shape { prefix: "AKIA", label: "aws-access-key", body: upper_digit, min: 16, max: 16 },
    Shape { prefix: "ASIA", label: "aws-access-key", body: upper_digit, min: 16, max: 16 },
    Shape { prefix: "AIza", label: "google-api-key", body: keyish, min: 35, max: 35 },
    Shape { prefix: "xoxb-", label: "slack-token", body: keyish, min: 10, max: 255 },
    Shape { prefix: "xoxp-", label: "slack-token", body: keyish, min: 10, max: 255 },
    Shape { prefix: "xoxa-", label: "slack-token", body: keyish, min: 10, max: 255 },
    Shape { prefix: "xoxs-", label: "slack-token", body: keyish, min: 10, max: 255 },
    Shape { prefix: "xoxr-", label: "slack-token", body: keyish, min: 10, max: 255 },
    Shape { prefix: "sk_live_", label: "stripe-key", body: alnum, min: 24, max: 255 },
    Shape { prefix: "rk_live_", label: "stripe-key", body: alnum, min: 24, max: 255 },
];

const PEM_BEGIN: &str = "-----BEGIN ";
const PEM_KEY: &str = "PRIVATE KEY-----";

fn shapes(text: &str) -> (String, Vec<Hit>) {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut hits = Vec::new();
    let (mut i, mut copied) = (0, 0);
    while i < b.len() {
        if !b[i].is_ascii() || (i > 0 && word(b[i - 1])) {
            i += 1;
            continue;
        }
        let rest = &text[i..];
        let mut end = None;
        let mut label = "";
        if rest.starts_with(PEM_BEGIN) && rest.lines().next().is_some_and(|l| l.trim_end().ends_with(PEM_KEY)) {
            // To the END line, or to the end of the text when it was cut off.
            let e = rest.find("-----END ").map_or(rest.len(), |s| {
                let after = &rest[s..];
                s + after.find(PEM_KEY).map_or(after.len(), |k| k + PEM_KEY.len())
            });
            end = Some(i + e);
            label = "private-key";
        } else if let Some(s) = SHAPES.iter().find(|s| rest.starts_with(s.prefix)) {
            let body = &b[i + s.prefix.len()..];
            let n = body.iter().take(s.max + 1).take_while(|c| (s.body)(**c)).count();
            if n >= s.min && n <= s.max {
                end = Some(i + s.prefix.len() + n);
                label = s.label;
            }
        }
        match end {
            Some(e) => {
                out.push_str(&text[copied..i]);
                let hit = Hit { label: label.into(), source: Source::Shape };
                out.push_str(&hit.placeholder());
                merge(&mut hits, vec![hit]);
                i = e;
                copied = e;
            }
            None => i += 1,
        }
    }
    out.push_str(&text[copied..]);
    (out, hits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(v: &[(&str, &str)]) -> impl Iterator<Item = (String, String)> {
        v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>().into_iter()
    }

    #[test]
    fn names_that_hold_secrets() {
        for n in ["GEMINI_API_KEY", "MODAL_TOKEN", "AWS_SECRET_ACCESS_KEY", "DB_PASSWORD", "apiKey", "GH_PAT"] {
            assert!(secret_name(n), "{n}");
        }
        for n in ["SSH_AUTH_SOCK", "KEY_PATH", "AWS_ACCESS_KEY_ID", "GIT_AUTHOR_NAME", "PWD", "KEYBOARD", "TOKEN_URL"] {
            assert!(!secret_name(n), "{n}");
        }
    }

    #[test]
    fn values_that_look_like_credentials() {
        assert!(secret_value("AIzaSyD-x9Q2abc"));
        assert!(secret_value("abcdefghijklmnopqrstuvwxyz"));
        for v in ["postgres", "short", "/home/u/.ssh/id", "12345678901", "changeme"] {
            assert!(!secret_value(v), "{v}");
        }
    }

    #[test]
    fn known_values_are_replaced_with_their_name() {
        let k = known_from(
            vars(&[
                ("MODAL_TOKEN", "as-Xy12_tok3n"),
                ("HOME", "/home/x"),
                ("DATABASE_URL", "postgres://u:Pa55word!@db/x"),
            ]),
            Source::Env,
            &[],
        );
        let r = apply("token=as-Xy12_tok3n url=postgres://u:Pa55word!@db/x home=/home/x", k.iter());
        assert_eq!(
            r.text,
            "token=[REDACTED:MODAL_TOKEN] url=postgres://u:[REDACTED:DATABASE_URL:password]@db/x home=/home/x"
        );
        assert_eq!(r.hits.len(), 2);
        assert_eq!(r.hits[0].label, "MODAL_TOKEN");
    }

    #[test]
    fn extra_names_from_config_count_regardless_of_name() {
        let k = known_from(vars(&[("WEIRD", "zzzz9")]), Source::Env, &["WEIRD".into()]);
        assert_eq!(apply("x zzzz9 y", k.iter()).text, "x [REDACTED:WEIRD] y");
    }

    #[test]
    fn a_value_exported_in_the_shell_is_redacted_from_then_on() {
        let value = "Sh3ll-exp0rted-v4lue";
        assert_eq!(redact_keys(&format!("x {value}")), format!("x {value}"));
        register_exported(vars(&[("SHELL_TEST_TOKEN", value), ("HOME", "/home/x")]));
        assert_eq!(redact_keys(&format!("x {value} /home/x")), "x [REDACTED:SHELL_TEST_TOKEN] /home/x");
        register_exported(vars(&[("SHELL_TEST_TOKEN", value)]));
        assert_eq!(EXPORTED.lock().unwrap().iter().filter(|k| k.value == value).count(), 1);
    }

    #[test]
    fn longest_value_wins() {
        let k = known_from(vars(&[("A_KEY", "abcdEFGH12"), ("B_KEY", "abcdEFGH12345678")]), Source::Env, &[]);
        assert_eq!(apply("abcdEFGH12345678", k.iter()).text, "[REDACTED:B_KEY]");
    }

    #[test]
    fn key_formats() {
        let gh = format!("ghp_{}", "a1B2".repeat(9));
        let (out, hits) = shapes(&format!("x {gh} y AKIAABCDEFGHIJKLMNOP sk-ant-api03-abcdefghijklmnopqrstuv"));
        assert_eq!(out, "x [REDACTED:github-token] y [REDACTED:aws-access-key] [REDACTED:anthropic-key]");
        assert_eq!(hits.len(), 3);
        // Not keys: inside a word, too short, too long for a fixed-length format.
        for s in ["task-abcdefghijklmnopqrstuvwxyz", "ghp_short", "AKIAABCDEFGHIJKLMNOPQ", "the sk- prefix"] {
            assert_eq!(shapes(s).0, s, "{s}");
        }
    }

    #[test]
    fn redact_keys_applies_the_key_formats_too() {
        let gh = format!("ghp_{}", "a1B2".repeat(9));
        let body = format!("{{\"error\": \"bad token {gh}\"}}");
        assert_eq!(redact_keys(&body), "{\"error\": \"bad token [REDACTED:github-token]\"}");
    }

    #[test]
    fn private_key_blocks_including_cut_off_ones() {
        let pem = "a\n-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\nBBBB\n-----END OPENSSH PRIVATE KEY-----\nb";
        assert_eq!(shapes(pem).0, "a\n[REDACTED:private-key]\nb");
        assert_eq!(shapes("-----BEGIN RSA PRIVATE KEY-----\nAAAA").0, "[REDACTED:private-key]");
        let public = "-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----";
        assert_eq!(shapes(public).0, public);
    }

    #[test]
    fn dotenv_files_are_read_and_templates_skipped() {
        let d = std::env::temp_dir().join(format!("mu-secrets-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(".env"), "# c\nexport STRIPE_SECRET=\"Sx9-abcdef12\"\nPORT=3000\n").unwrap();
        std::fs::write(d.join(".env.example"), "OTHER_TOKEN=Ex4mple-value\n").unwrap();
        let k = dotenv_within(&d, Duration::ZERO);
        assert_eq!(k.len(), 1);
        assert_eq!(k[0].hit, Hit { label: "STRIPE_SECRET".into(), source: Source::DotEnv });
        // A changed file is read again.
        std::fs::write(d.join(".env"), "STRIPE_SECRET=Nw-value-9999\n").unwrap();
        assert_eq!(dotenv_within(&d, Duration::ZERO)[0].value, "Nw-value-9999");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn dotenv_values_of_every_directory_seen_stay_masked() {
        let base = std::env::temp_dir().join(format!("mu-secrets-{}", uuid::Uuid::new_v4()));
        let (a, b) = (base.join("a"), base.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join(".env"), "A_SECRET=Aa-secret-1111\n").unwrap();
        std::fs::write(b.join(".env"), "B_SECRET=Bb-secret-2222\n").unwrap();
        let text = "x Aa-secret-1111 y Bb-secret-2222";
        assert_eq!(redact(text, &a).text, "x [REDACTED:A_SECRET] y Bb-secret-2222");
        let r = redact(text, &b);
        assert_eq!(r.text, "x [REDACTED:A_SECRET] y [REDACTED:B_SECRET]");
        let mut v = serde_json::json!({"k": text});
        redact_json(&mut v, &b);
        assert_eq!(v["k"], "x [REDACTED:A_SECRET] y [REDACTED:B_SECRET]");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn guard_refuses_writing_a_placeholder_back() {
        let h = Hit { label: "GUARD_TEST_TOKEN".into(), source: Source::Env };
        EMITTED.lock().unwrap().insert(h.clone());
        let cmd = serde_json::json!({"command": format!("curl -H 'X: {}'", h.placeholder())});
        let e = guard("bash", &cmd).unwrap_err();
        assert!(e.contains("\"$GUARD_TEST_TOKEN\""), "{e}");
        assert!(guard("edit", &serde_json::json!({"input": format!("+K={}", h.placeholder())})).is_err());
        assert!(guard("read", &cmd).is_ok());
        // A placeholder mu never handed out is ordinary text.
        assert!(guard("bash", &serde_json::json!({"command": "echo [REDACTED:NEVER_SEEN]"})).is_ok());
    }

    #[test]
    fn feedback_names_the_variables() {
        let f = feedback(&[
            Hit { label: "MODAL_TOKEN".into(), source: Source::Env },
            Hit { label: "github-token".into(), source: Source::Shape },
        ]);
        assert!(f.contains("[REDACTED:MODAL_TOKEN] (environment variable)"), "{f}");
        assert!(f.contains("\"$MODAL_TOKEN\""), "{f}");
    }

    #[test]
    fn prompted_secret_matches_short_values_and_exact_whitespace_across_reads() {
        let secret = " é\n\t ";
        let mut r =
            PromptedRedactor::new("EXACT_TEST_SECRET".into(), mu_common::secret::Secret::new(secret.into())).unwrap();
        assert_eq!(r.push(b"out \xc3").as_slice(), b"out");
        assert!(r.push(b"\xa9\n\t").is_empty());
        assert_eq!(r.push(b"  end").as_slice(), b"[REDACTED:EXACT_TEST_SECRET] end");
        assert!(r.finish().is_empty());
        drop(r);
        assert_eq!(redact_keys(secret), secret, "the prompted value never enters the general redactor");
        assert!(guard("bash", &serde_json::json!({"command": "[REDACTED:EXACT_TEST_SECRET]"})).is_err());
    }

    #[test]
    fn prompted_secret_withholds_a_partial_match_even_if_the_read_ends() {
        let mut r = PromptedRedactor::new("PIN".into(), mu_common::secret::Secret::new("abab".into())).unwrap();
        assert_eq!(r.push(b"aa").as_slice(), b"a");
        assert_eq!(r.push(b"bab-aba").as_slice(), b"[REDACTED:PIN]-");
        assert_eq!(r.finish(), b"[REDACTED:PIN]");
    }
}
