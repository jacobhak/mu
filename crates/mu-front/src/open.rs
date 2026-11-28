//! Opening a link in the user's browser, which a sign-in asks for and the front end carries out.

/// A sign-in link the front end may open. It comes from the host, which may be a remote agent, so
/// `openable` decides whether the front end does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenUrl {
    pub url: String,
    /// The one host the link must be on; any when `None`.
    pub host: Option<String>,
}

impl OpenUrl {
    pub fn new(url: &str, host: Option<&str>) -> Self {
        Self { url: url.to_string(), host: host.map(str::to_string) }
    }

    pub fn allowed(&self) -> bool {
        openable(&self.url, self.host.as_deref())
    }
}

/// Whether the front end may open `url`: `https`, with nothing in it a shell or terminal could
/// misread, and when `host` is given, on that host alone with no userinfo or port.
pub fn openable(url: &str, host: Option<&str>) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    if url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    host.is_none_or(|h| h.eq_ignore_ascii_case(authority))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTH: Option<&str> = Some("auth.openai.com");

    #[test]
    fn only_https_urls_on_the_given_host_open() {
        assert!(openable("https://auth.openai.com/api/accounts/authorize?client_id=x&state=y", AUTH));
        for bad in [
            "http://auth.openai.com/a",
            "file:///etc/passwd",
            "https://auth.openai.com.evil.example/a",
            "https://auth.openai.com@evil.example/a",
            "https://evil.example/https://auth.openai.com/",
            "https://auth.openai.com:8443/a",
            "https://auth.openai.com/a b",
            "https://auth.openai.com/a\n--flag",
            "-https://auth.openai.com/",
            "",
        ] {
            assert!(!openable(bad, AUTH), "{bad}");
        }
    }

    #[test]
    fn without_a_host_only_https_links_without_control_characters_or_whitespace_open() {
        assert!(openable("https://auth.example/authorize?client_id=x&state=y", None));
        assert!(openable("https://127.0.0.1:8443/a", None), "any host: the server's own sign-in page");
        for bad in [
            "http://auth.example/a",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://auth.example/a b",
            "https://auth.example/a\tb",
            "https://auth.example/a\n--flag",
            "https://auth.example/a\u{1b}[31m",
            "https://auth.example/a\\b",
            "-https://auth.example/",
            " https://auth.example/",
            "",
        ] {
            assert!(!openable(bad, None), "{bad:?}");
        }
    }

    #[test]
    fn the_effect_asks_the_same_question() {
        assert!(OpenUrl::new("https://auth.openai.com/a", AUTH).allowed());
        assert!(!OpenUrl::new("https://evil.example/a", AUTH).allowed());
        assert!(OpenUrl::new("https://evil.example/a", None).allowed());
    }
}
