//! GitHub credentials: `GH_TOKEN`, `GITHUB_TOKEN`, else `gh auth token`.
use std::time::Duration;

const GH_TIMEOUT: Duration = Duration::from_secs(5);

/// An API token. Never shown by `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

impl Token {
    /// `None` when the text is empty after trimming.
    pub fn new(value: &str) -> Option<Self> {
        let v = value.trim();
        (!v.is_empty()).then(|| Self(v.to_string()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Environment first, then one `gh auth token` run. `None` leaves PR features off.
    pub async fn discover() -> Option<Self> {
        let get = |k: &str| std::env::var(k).ok();
        if !Self::may_look(get) {
            return None;
        }
        if let Some(t) = Self::from_env(get) {
            return Some(t);
        }
        Self::from_gh().await
    }

    /// A process a test started (`MU_TEST_HOME`) never takes the machine's own token, unless the test points GitHub
    /// at a fake of its own (`MU_GITHUB_API`): a test must not reach api.github.com with whoever runs it.
    pub(crate) fn may_look(get: impl Fn(&str) -> Option<String>) -> bool {
        get("MU_TEST_HOME").is_none() || get("MU_GITHUB_API").is_some_and(|v| !v.trim().is_empty())
    }

    pub(crate) fn from_env(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        ["GH_TOKEN", "GITHUB_TOKEN"].into_iter().find_map(|k| get(k).and_then(|v| Self::new(&v)))
    }

    async fn from_gh() -> Option<Self> {
        let mut cmd = tokio::process::Command::new("gh");
        cmd.args(["auth", "token"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let out = tokio::time::timeout(GH_TIMEOUT, cmd.output()).await.ok()?.ok()?;
        if !out.status.success() {
            return None;
        }
        Self::new(&String::from_utf8_lossy(&out.stdout))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_the_value() {
        let t = Token::new("ghp_secret").unwrap();
        assert!(!format!("{t:?}").contains("secret"));
        assert_eq!(t.expose(), "ghp_secret");
    }

    #[test]
    fn a_process_a_test_started_looks_for_no_token_unless_github_is_faked() {
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        assert!(Token::may_look(env(&[("GH_TOKEN", "t")])), "a user's process looks");
        assert!(!Token::may_look(env(&[("MU_TEST_HOME", "/tmp/h"), ("GH_TOKEN", "t")])));
        assert!(!Token::may_look(env(&[("MU_TEST_HOME", "/tmp/h"), ("MU_GITHUB_API", " ")])));
        assert!(Token::may_look(env(&[("MU_TEST_HOME", "/tmp/h"), ("MU_GITHUB_API", "http://127.0.0.1:1")])));
    }

    #[test]
    fn gh_token_wins_over_github_token() {
        let env = |k: &str| match k {
            "GH_TOKEN" => Some(" a\n".to_string()),
            "GITHUB_TOKEN" => Some("b".to_string()),
            _ => None,
        };
        assert_eq!(Token::from_env(env).unwrap().expose(), "a");
    }

    #[test]
    fn empty_values_fall_through() {
        let env = |k: &str| match k {
            "GH_TOKEN" => Some("  ".to_string()),
            "GITHUB_TOKEN" => Some("b".to_string()),
            _ => None,
        };
        assert_eq!(Token::from_env(env).unwrap().expose(), "b");
        assert!(Token::from_env(|_| None).is_none());
    }
}
