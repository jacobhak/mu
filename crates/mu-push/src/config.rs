//! Broker configuration. The TOML holds no secrets, only paths to secret
//! files, which must not be readable by group or others.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

const MIN_SECRET_LEN: usize = 32;
const MAX_SOURCE_LEN: usize = 256;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Loopback address behind the TLS proxy.
    pub listen: SocketAddr,
    pub database: PathBuf,
    /// Bearer secret for enroll, refresh, pair, remove and resolve.
    pub enroll_secret_file: PathBuf,
    #[serde(default)]
    pub apns: Option<ApnsConfig>,
    #[serde(default)]
    pub web_push: Option<WebPushConfig>,
    #[serde(default, rename = "publisher")]
    pub publishers: Vec<PublisherConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApnsConfig {
    pub topic: String,
    pub team_id: String,
    pub key_id: String,
    /// The `.p8` signing key.
    pub key_file: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebPushConfig {
    /// RFC 8292 VAPID `sub` claim (`mailto:...` or `https://...`).
    pub subject: String,
    /// File containing a base64url 32-byte P-256 private scalar or PKCS#8 PEM.
    pub vapid_key_file: PathBuf,
    /// Optional public HTTPS URL of this broker's PWA, returned on `/v1/pair`.
    #[serde(default)]
    pub public_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublisherConfig {
    pub name: String,
    /// Bearer secret for `publish`, one per publisher.
    pub secret_file: PathBuf,
    /// Reported by `resolve` for this publisher's events; empty means local.
    #[serde(default)]
    pub source: String,
}

impl Config {
    /// Parse and check everything that does not touch secret files.
    pub fn load_unchecked(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let mut cfg: Config = toml::from_str(text).context("parse config")?;
        if let Some(web) = &mut cfg.web_push
            && let Some(url) = &mut web.public_url
        {
            *url = url.trim_end_matches('/').to_owned();
        }
        cfg.check()?;
        Ok(cfg)
    }

    fn check(&self) -> Result<()> {
        let ip: IpAddr = self.listen.ip();
        if !ip.is_loopback() {
            bail!("listen must be a loopback address (the broker sits behind a TLS proxy)");
        }
        if self.apns.is_none() && self.web_push.is_none() {
            bail!("at least one of [apns] or [web_push] is required");
        }
        if let Some(web) = &self.web_push {
            if !web.subject.starts_with("mailto:") && !web.subject.starts_with("https://") {
                bail!("web_push.subject must start with mailto: or https://");
            }
            if let Some(url) = &web.public_url {
                let parsed = reqwest::Url::parse(url).context("parse web_push.public_url")?;
                if parsed.scheme() != "https"
                    || parsed.host_str().is_none()
                    || !parsed.username().is_empty()
                    || parsed.password().is_some()
                    || parsed.path() != "/"
                    || parsed.query().is_some()
                    || parsed.fragment().is_some()
                {
                    bail!("web_push.public_url must be a root https:// origin URL");
                }
            }
        }
        if self.publishers.is_empty() {
            bail!("at least one [[publisher]] is required");
        }
        let mut names = std::collections::HashSet::new();
        for p in &self.publishers {
            if p.name.is_empty() || !names.insert(p.name.as_str()) {
                bail!("publisher names must be non-empty and unique");
            }
            if p.source.len() > MAX_SOURCE_LEN {
                bail!("publisher {}: source is longer than {MAX_SOURCE_LEN} bytes", p.name);
            }
        }
        Ok(())
    }

    /// Read the enrollment and publisher secrets, refusing files that are not
    /// private, too short or shared between credentials.
    pub fn read_secrets(&self) -> Result<Secrets> {
        let enroll = read_secret(&self.enroll_secret_file)?;
        let mut publishers = Vec::new();
        for p in &self.publishers {
            let s = read_secret(&p.secret_file).with_context(|| format!("publisher {}", p.name))?;
            publishers.push((p.name.clone(), p.source.clone(), s));
        }
        let mut all: Vec<&str> = publishers.iter().map(|p| p.2.as_str()).collect();
        all.push(&enroll);
        let distinct: std::collections::HashSet<_> = all.iter().collect();
        if distinct.len() != all.len() {
            bail!("the enrollment secret and every publisher secret must differ");
        }
        if let Some(apns) = &self.apns {
            check_private(&apns.key_file)?;
        }
        if let Some(web) = &self.web_push {
            check_private(&web.vapid_key_file)?;
        }
        Ok(Secrets { enroll, publishers })
    }
}

pub struct Secrets {
    pub enroll: String,
    /// (name, source, secret)
    pub publishers: Vec<(String, String, String)>,
}

fn read_secret(path: &Path) -> Result<String> {
    check_private(path)?;
    let s = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let s = s.trim().to_string();
    if s.len() < MIN_SECRET_LEN {
        bail!("{}: secret must be at least {MIN_SECRET_LEN} characters", path.display());
    }
    Ok(s)
}

#[cfg(unix)]
fn check_private(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path).with_context(|| format!("stat {}", path.display()))?;
    if !meta.is_file() {
        bail!("{}: not a regular file", path.display());
    }
    if meta.permissions().mode() & 0o077 != 0 {
        bail!("{}: must not be accessible by group or others (chmod 600)", path.display());
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_private(_: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD_APNS: &str = r#"
listen = "127.0.0.1:8787"
database = "/tmp/p.db"
enroll_secret_file = "/tmp/enroll"
[apns]
topic = "t"
team_id = "T"
key_id = "K"
key_file = "/tmp/k.p8"
[[publisher]]
name = "laptop"
secret_file = "/tmp/pub"
"#;

    const GOOD_WEB: &str = r#"
listen = "127.0.0.1:8787"
database = "/tmp/p.db"
enroll_secret_file = "/tmp/enroll"
[web_push]
subject = "mailto:me@example.com"
vapid_key_file = "/tmp/vapid"
public_url = "https://push.example.com/"
[[publisher]]
name = "laptop"
secret_file = "/tmp/pub"
"#;

    #[test]
    fn parses_apns_or_web_push_and_trims_public_url() {
        let c = Config::parse(GOOD_APNS).expect("parse apns");
        assert_eq!(c.publishers[0].source, "");
        assert!(c.apns.is_some() && c.web_push.is_none());

        let w = Config::parse(GOOD_WEB).expect("parse web");
        assert!(w.apns.is_none() && w.web_push.is_some());
        assert_eq!(w.web_push.as_ref().and_then(|x| x.public_url.as_deref()), Some("https://push.example.com"));
    }

    #[test]
    fn rejects_missing_delivery_or_invalid_web_push() {
        let neither = r#"
listen = "127.0.0.1:8787"
database = "/tmp/p.db"
enroll_secret_file = "/tmp/enroll"
[[publisher]]
name = "laptop"
secret_file = "/tmp/pub"
"#;
        assert!(Config::parse(neither).is_err());
        assert!(Config::parse(&GOOD_WEB.replace("mailto:me@example.com", "me@example.com")).is_err());
        assert!(Config::parse(&GOOD_WEB.replace("https://push.example.com/", "http://push.example.com")).is_err());
        assert!(Config::parse(&GOOD_WEB.replace("https://push.example.com/", "https://push.example.com/sub")).is_err());
    }

    #[test]
    fn rejects_non_loopback_listen_unknown_keys_and_duplicate_names() {
        assert!(Config::parse(&GOOD_APNS.replace("127.0.0.1", "0.0.0.0")).is_err());
        assert!(Config::parse(&format!("{GOOD_APNS}\nbogus = 1")).is_err());
        let dup = format!("{GOOD_APNS}\n[[publisher]]\nname = \"laptop\"\nsecret_file = \"/x\"\n");
        assert!(Config::parse(&dup).is_err());
        assert!(Config::parse(&GOOD_APNS.replace("[[publisher]]", "[[nothing]]")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn secrets_must_be_private_long_and_distinct() {
        use std::os::unix::fs::PermissionsExt;
        let dir = mu_testutil::tmp();
        let write = |name: &str, body: &str, mode: u32| {
            let p = dir.path().join(name);
            std::fs::write(&p, body).expect("write");
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).expect("chmod");
            p
        };
        let long_a = "a".repeat(40);
        let long_b = "b".repeat(40);
        let key = write("k.p8", "key", 0o600);
        let mut c = Config::parse(GOOD_APNS).expect("parse");
        c.apns.as_mut().expect("apns").key_file = key;
        c.enroll_secret_file = write("enroll", &long_a, 0o600);
        c.publishers[0].secret_file = write("pub", &format!("{long_b}\n"), 0o600);
        let s = c.read_secrets().expect("secrets");
        assert_eq!(s.publishers[0].2, long_b, "trailing newline trimmed");

        c.publishers[0].secret_file = write("loose", &long_b, 0o644);
        assert!(c.read_secrets().is_err(), "group/world readable");
        c.publishers[0].secret_file = write("short", "short", 0o600);
        assert!(c.read_secrets().is_err(), "too short");
        c.publishers[0].secret_file = write("same", &long_a, 0o600);
        assert!(c.read_secrets().is_err(), "shared with enroll");
    }
}
