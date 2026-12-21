//! Push enrollment and tap resolution through the SSH host's one-shot `mu push` command.
//!
//! One JSON line goes to the command's stdin and one JSON line comes back, so the device token and the opaque IDs
//! never reach an SSH command line. Only the SSH host's own broker is asked; a gateway destination is not.

use std::time::Duration;

use anyhow::{Context, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::timeout;
use uuid::Uuid;

use crate::{MobileClient, MobileError, failed, ssh};

const PUSH_TIMEOUT: Duration = Duration::from_secs(30);
/// APNs tokens are 32 bytes today; leave room without accepting anything unbounded.
const TOKEN_HEX_MAX: usize = 200;
const UUID_LEN: usize = 36;

/// Where an opened notification leads: the session source (empty for the SSH host itself) and the session in it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PushTarget {
    pub source: String,
    pub session: String,
}

/// A short-lived Web Push pairing code and the broker PWA URL to open on the phone.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PushPairing {
    pub code: String,
    pub url: String,
    pub expires_in: u64,
}

#[derive(Deserialize)]
struct Resolved {
    source: String,
    session: String,
}

#[derive(Deserialize)]
struct Pairing {
    code: String,
    url: String,
    expires_in: u64,
}

/// A canonical UUID string of version 4; passed on exactly as given.
fn uuid4(what: &str, value: &str) -> Result<(), MobileError> {
    let ok = value.len() == UUID_LEN && Uuid::parse_str(value).is_ok_and(|u| u.get_version_num() == 4);
    if ok { Ok(()) } else { Err(failed(format!("{what} is not a version 4 UUID"))) }
}

fn token_hex(token: &str) -> Result<(), MobileError> {
    let ok = !token.is_empty()
        && token.len() <= TOKEN_HEX_MAX
        && token.len().is_multiple_of(2)
        && token.bytes().all(|b| b.is_ascii_hexdigit());
    if ok { Ok(()) } else { Err(failed("The device token is not hexadecimal")) }
}

/// The request line for `op`, validated; the error never repeats the value that failed.
fn request_line(op: &str, registration: &str, token: Option<&str>, event: Option<&str>) -> Result<String, MobileError> {
    uuid4("The registration", registration)?;
    let mut request = json!({ "op": op, "registration": registration });
    if let Some(token) = token {
        token_hex(token)?;
        request["token"] = Value::String(token.to_owned());
    }
    if let Some(event) = event {
        uuid4("The event", event)?;
        request["event"] = Value::String(event.to_owned());
    }
    Ok(format!("{request}\n"))
}

/// The one reply line: a JSON object, nothing else.
fn reply_object(out: &[u8]) -> anyhow::Result<serde_json::Map<String, Value>> {
    let text = std::str::from_utf8(out).context("the push reply is not UTF-8")?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    if line.is_empty() || line.contains('\n') {
        bail!("the push reply is not one line");
    }
    match serde_json::from_str(line).context("the push reply is not JSON")? {
        Value::Object(map) => Ok(map),
        _ => bail!("the push reply is not an object"),
    }
}

fn empty_reply(out: &[u8]) -> anyhow::Result<()> {
    if !reply_object(out)?.is_empty() {
        bail!("the push reply was not empty");
    }
    Ok(())
}

fn resolved_reply(out: &[u8]) -> anyhow::Result<PushTarget> {
    let resolved: Resolved = serde_json::from_value(Value::Object(reply_object(out)?))
        .context("the push reply has no source and session")?;
    if resolved.session.is_empty() {
        bail!("the push reply names no session");
    }
    Ok(PushTarget { source: resolved.source, session: resolved.session })
}

fn pairing_reply(out: &[u8]) -> anyhow::Result<PushPairing> {
    let pairing: Pairing =
        serde_json::from_value(Value::Object(reply_object(out)?)).context("the push reply has no pairing details")?;
    let trimmed = pairing.url.trim_end_matches('/');
    let valid_root = trimmed
        .strip_prefix("https://")
        .is_some_and(|rest| !rest.is_empty() && !rest.contains(['/', '?', '#', '@']));
    if pairing.code.is_empty() || !valid_root || pairing.expires_in == 0 {
        bail!("the push pairing reply is invalid");
    }
    Ok(PushPairing { code: pairing.code, url: trimmed.to_owned(), expires_in: pairing.expires_in })
}

impl MobileClient {
    fn push_call(&self, line: String) -> Result<Vec<u8>, MobileError> {
        let host = self.host()?;
        let command = ssh::push_command(&host.profile).map_err(failed)?;
        self.runtime
            .block_on(async {
                timeout(PUSH_TIMEOUT, host.connection.run_with_input(&command, Some(line.as_bytes()))).await
            })
            .map_err(|_| failed("The push request timed out"))?
            .map_err(|e| failed(format!("{e:#}")))
    }
}

#[uniffi::export]
impl MobileClient {
    /// Registers this device's APNs token under `registration` with the SSH host's broker.
    pub fn push_enroll(&self, registration: String, token: String) -> Result<(), MobileError> {
        let line = request_line("enroll", &registration, Some(&token), None)?;
        empty_reply(&self.push_call(line)?).map_err(failed)
    }

    /// Updates the token of a registration the broker already has. It never creates one.
    pub fn push_refresh(&self, registration: String, token: String) -> Result<(), MobileError> {
        let line = request_line("refresh", &registration, Some(&token), None)?;
        empty_reply(&self.push_call(line)?).map_err(failed)
    }

    /// Mints a short-lived Web Push pairing code for `registration` at the SSH host's broker.
    pub fn push_pair(&self, registration: String) -> Result<PushPairing, MobileError> {
        let line = request_line("pair", &registration, None, None)?;
        pairing_reply(&self.push_call(line)?).map_err(failed)
    }

    /// Revokes `registration` at the broker.
    pub fn push_remove(&self, registration: String) -> Result<(), MobileError> {
        let line = request_line("remove", &registration, None, None)?;
        empty_reply(&self.push_call(line)?).map_err(failed)
    }

    /// The session a notification's opaque `event` leads to.
    pub fn push_resolve(&self, registration: String, event: String) -> Result<PushTarget, MobileError> {
        let line = request_line("resolve", &registration, None, Some(&event))?;
        resolved_reply(&self.push_call(line)?).map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REG: &str = "6f1d3f0a-5b7e-4c53-9a43-0d9d2b1c8e11";
    const EVENT: &str = "0c6b7e52-3d1a-4f28-8e0f-7a52c4b9d6aa";

    fn parsed(line: &str) -> Value {
        assert!(line.ends_with('\n') && !line[..line.len() - 1].contains('\n'));
        serde_json::from_str(line).unwrap()
    }

    #[test]
    fn requests_are_one_snake_case_line_with_only_their_own_fields() {
        let enroll = request_line("enroll", REG, Some("abcdef01"), None).unwrap();
        assert_eq!(parsed(&enroll), json!({"op": "enroll", "registration": REG, "token": "abcdef01"}));
        let pair = request_line("pair", REG, None, None).unwrap();
        assert_eq!(parsed(&pair), json!({"op": "pair", "registration": REG}));
        let remove = request_line("remove", REG, None, None).unwrap();
        assert_eq!(parsed(&remove), json!({"op": "remove", "registration": REG}));
        let resolve = request_line("resolve", REG, None, Some(EVENT)).unwrap();
        assert_eq!(parsed(&resolve), json!({"op": "resolve", "registration": REG, "event": EVENT}));
    }

    #[test]
    fn identifiers_must_be_version_four_uuids_and_the_token_hex() {
        for bad in ["", "not-a-uuid", "6f1d3f0a5b7e4c539a430d9d2b1c8e11", "6f1d3f0a-5b7e-1c53-9a43-0d9d2b1c8e11"] {
            assert!(request_line("remove", bad, None, None).is_err(), "{bad:?}");
            assert!(request_line("resolve", REG, None, Some(bad)).is_err(), "{bad:?}");
        }
        let long = "ab".repeat(TOKEN_HEX_MAX);
        for bad in ["", "abc", "zz", "ab cd", long.as_str()] {
            assert!(request_line("enroll", REG, Some(bad), None).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_rejected_value_is_not_echoed_in_the_error() {
        let secret = "deadbeefzz";
        let err = request_line("enroll", REG, Some(secret), None).unwrap_err().to_string();
        assert!(!err.contains(secret), "{err}");
    }

    #[test]
    fn acknowledgements_are_exactly_an_empty_object() {
        empty_reply(b"{}\n").unwrap();
        empty_reply(b"{}").unwrap();
        for bad in [&b""[..], b"\n", b"{\"x\":1}\n", b"[]\n", b"{}\n{}\n", b"nope\n", &[0xff, b'\n']] {
            assert!(empty_reply(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_resolved_target_keeps_an_empty_source_and_needs_a_session() {
        let local = resolved_reply(br#"{"source":"","session":"s1"}"#).unwrap();
        assert_eq!(local, PushTarget { source: String::new(), session: "s1".into() });
        let remote = resolved_reply(b"{\"source\":\"build\",\"session\":\"s2\"}\n").unwrap();
        assert_eq!((remote.source.as_str(), remote.session.as_str()), ("build", "s2"));
        for bad in [&br#"{"source":"x"}"#[..], br#"{"source":"","session":""}"#, br#"{"source":1,"session":"s"}"#] {
            assert!(resolved_reply(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn pairing_reply_requires_code_https_url_and_ttl() {
        let ok = pairing_reply(br#"{"code":"ABCD-2345-EFGH","url":"https://push.example.com","expires_in":300}"#).unwrap();
        assert_eq!(
            ok,
            PushPairing { code: "ABCD-2345-EFGH".into(), url: "https://push.example.com".into(), expires_in: 300 }
        );
        for bad in [
            &br#"{"code":"","url":"https://push.example.com","expires_in":300}"#[..],
            br#"{"code":"ABCD-2345-EFGH","url":"http://push.example.com","expires_in":300}"#,
            br#"{"code":"ABCD-2345-EFGH","url":"https://push.example.com","expires_in":0}"#,
        ] {
            assert!(pairing_reply(bad).is_err());
        }
    }

    #[test]
    fn push_needs_a_host_first() {
        let client = MobileClient::new().unwrap();
        assert!(client.push_pair(REG.into()).is_err());
        assert!(client.push_remove(REG.into()).is_err());
        assert!(client.push_resolve(REG.into(), EVENT.into()).is_err());
    }
}
