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

/// Whether the front end may hand `url`, which an ask option's artifact named, to the system's opener: a web address
/// with nothing in it a shell or terminal could misread.
pub fn web_page(url: &str) -> bool {
    let rest = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://"));
    rest.is_some_and(|r| !r.is_empty()) && !url.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\')
}

/// Files the system's app would run rather than show: never handed to the opener. Matched on the extension alone.
pub const NEVER_OPEN: [&str; 32] = [
    "app",
    "command",
    "desktop",
    "terminal",
    "scpt",
    "workflow",
    "jar",
    "dmg",
    "pkg",
    "exe",
    "bat",
    "cmd",
    "com",
    "msi",
    "ps1",
    "lnk",
    "url",
    "webloc",
    "inetloc",
    "sh",
    "bash",
    "zsh",
    "fish",
    "py",
    "pl",
    "rb",
    "js",
    "applescript",
    "osascript",
    "run",
    "bin",
    "appimage",
];

/// The extension that keeps `path` from being opened, if it has one.
pub fn never_opened(path: &str) -> Option<String> {
    let ext = std::path::Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    NEVER_OPEN.contains(&ext.as_str()).then_some(ext)
}

/// The path to hand to the opener for a file on this machine: `path` with its symlinks resolved, refused when its own
/// extension or the resolved one is in `NEVER_OPEN`. Reads the file system.
#[cfg(feature = "local-host")]
pub fn resolve_for_open(path: &str) -> Result<std::path::PathBuf, String> {
    if let Some(ext) = never_opened(path) {
        return Err(format!("Refusing to open a {ext} file; it would run"));
    }
    let real = std::fs::canonicalize(path).map_err(|e| format!("{path}: {e}"))?;
    if let Some(ext) = never_opened(&real.to_string_lossy()) {
        return Err(format!("Refusing to open a {ext} file; it would run"));
    }
    Ok(real)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_opens_only_as_a_plain_web_address() {
        assert!(web_page("https://example.com/a?b=c") && web_page("http://localhost:8000/x.html"));
        for bad in
            ["file:///etc/passwd", "javascript:alert(1)", "https://", "http://a b", "https://a\n/b", "ftp://x", ""]
        {
            assert!(!web_page(bad), "{bad:?}");
        }
    }

    #[test]
    fn programs_that_run_are_never_opened() {
        assert_eq!(never_opened("/tmp/Run.COMMAND").as_deref(), Some("command"));
        assert_eq!(never_opened("/tmp/page.html"), None);
        for script in ["a.sh", "a.BASH", "a.zsh", "a.fish", "a.py", "a.pl", "a.rb", "a.js", "a.applescript"] {
            assert!(never_opened(script).is_some(), "{script}");
        }
        for script in ["a.osascript", "a.run", "a.bin", "a.AppImage"] {
            assert!(never_opened(script).is_some(), "{script}");
        }
    }

    #[cfg(feature = "local-host")]
    #[test]
    fn a_symlink_is_judged_by_the_file_it_points_to() {
        let dir = std::env::temp_dir().join(format!("mu-open-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (script, notes) = (dir.join("run.sh"), dir.join("notes.txt"));
        std::fs::write(&script, "echo hi").unwrap();
        std::fs::write(&notes, "hi").unwrap();
        let (harmless, sneaky) = (dir.join("harmless.txt"), dir.join("sneaky.txt"));
        std::os::unix::fs::symlink(&script, &sneaky).unwrap();
        std::os::unix::fs::symlink(&notes, &harmless).unwrap();
        let refused = resolve_for_open(sneaky.to_str().unwrap()).unwrap_err();
        assert!(refused.contains("sh file"), "{refused}");
        assert_eq!(resolve_for_open(harmless.to_str().unwrap()).unwrap(), std::fs::canonicalize(&notes).unwrap());
        assert!(resolve_for_open(script.to_str().unwrap()).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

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
