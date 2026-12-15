//! Unlocks an agent's sealed state with this device's SSH identity, over the agent's own host calls. The data key is
//! unwrapped here, sent once to the agent in `state_unlock` and dropped; nothing is kept on the device.

use anyhow::{Result, anyhow, bail};
use russh::keys::ssh_key::LineEnding;

use crate::{Host, MobileClient, MobileError, Route, failed};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mu_common::sealed::{self, Kind, SealedError, Wrapped};
use mu_front::host::state::{STATE_STATUS, STATE_UNLOCK, STATE_WRAPPED, StateStatus};
use serde_json::{Value, json};
use zeroize::Zeroizing;

/// Host calls on the agent whose state is locked.
pub(crate) trait Calls {
    async fn call(&mut self, name: &str, args: Value) -> Result<Value>;
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Nothing sealed, or already open.
    Open,
    Unlocked,
}

pub(crate) async fn unlock(calls: &mut impl Calls, private_key: &str) -> Result<Outcome> {
    let status = calls.call(STATE_STATUS, Value::Null).await?;
    let status: StateStatus = serde_json::from_value(status).map_err(|e| anyhow!("unreadable state status: {e}"))?;
    if !status.locked {
        return Ok(Outcome::Open);
    }
    match status.kind {
        Some(Kind::Recipients) => {}
        Some(Kind::Raw) => bail!("the agent's state key comes from its own configuration: it cannot be unlocked here"),
        None => bail!("The agent has not configured a state key"),
    }
    let wrapped: Wrapped = serde_json::from_value(calls.call(STATE_WRAPPED, Value::Null).await?)
        .map_err(|e| anyhow!("the agent's wrapped key is unreadable: {e}"))?;
    let dk = match sealed::unwrap_with_identity(&wrapped, private_key, None) {
        Ok(dk) => dk,
        Err(SealedError::NotARecipient) => {
            let accepted: Vec<&str> = wrapped.entries.iter().map(|e| e.fingerprint.as_str()).collect();
            bail!("this device's SSH key is not one that unlocks the agent; it accepts {}", accepted.join(", "))
        }
        Err(e) => bail!("this device's SSH key cannot unlock the agent: {e}"),
    };
    let text = Zeroizing::new(STANDARD.encode(dk.as_bytes()));
    drop(dk);
    let args = json!({ "dk": text.as_str() });
    drop(text);
    calls.call(STATE_UNLOCK, args).await.map_err(|e| anyhow!("the agent refused the key: {e}"))?;
    Ok(Outcome::Unlocked)
}

/// The agent's own host calls, one short observer connection each.
struct Observer<'a> {
    host: &'a Host,
    command: String,
}

impl Calls for Observer<'_> {
    async fn call(&mut self, name: &str, args: Value) -> Result<Value> {
        crate::lifecycle::observer_call(self.host, &self.command, name, args).await
    }
}

#[uniffi::export]
impl MobileClient {
    /// Unlocks the sealed state of the live agent `id` with this device's SSH key. Only a direct host: a gateway
    /// destination's agent is unlocked where its source runs.
    pub fn unlock_agent(&self, id: String) -> Result<String, MobileError> {
        let host = self.host()?;
        if let Route::Remote(name) = &host.route {
            return Err(crate::gateway::unsupported(name, "Unlocking an agent"));
        }
        let key = self.identity.key().to_openssh(LineEnding::LF).map_err(|_| failed("Could not read the SSH key"))?;
        let command = crate::ssh::attach_command(&host.profile, &id).map_err(failed)?;
        let outcome = self.block(async { unlock(&mut Observer { host: &host, command }, &key).await })?;
        Ok(match outcome {
            Outcome::Unlocked => "The agent's state is unlocked.".into(),
            Outcome::Open => "The agent's state is not locked.".into(),
        })
    }
}

#[cfg(test)]
pub(crate) static SEALED: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
mod tests {
    use super::*;
    use mu_common::sealed::Dk;
    use russh::keys::{Algorithm, PrivateKey, ssh_key::LineEnding};

    /// The agent's side of the three calls, over a real sealed profile in a temporary directory.
    struct Agent {
        home: std::path::PathBuf,
        calls: Vec<String>,
    }

    impl Calls for Agent {
        async fn call(&mut self, name: &str, args: Value) -> Result<Value> {
            self.calls.push(name.into());
            match name {
                "state_status" => Ok(json!({
                    "enabled": true, "initialised": true, "locked": !sealed::is_unlocked(), "kind": "recipients",
                })),
                "state_wrapped" => Ok(serde_json::to_value(sealed::wrapped(&self.home)?)?),
                "state_unlock" => {
                    let bytes = STANDARD.decode(args["dk"].as_str().unwrap())?;
                    let dk = Dk::from_bytes(bytes.try_into().map_err(|_| anyhow!("bad key"))?);
                    sealed::unlock_with_dk(&self.home, &dk).map_err(|e| anyhow!("{e}"))?;
                    Ok(Value::Null)
                }
                other => bail!("unexpected call {other}"),
            }
        }
    }

    fn key() -> PrivateKey {
        PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()
    }

    fn pem(key: &PrivateKey) -> Zeroizing<String> {
        key.to_openssh(LineEnding::LF).unwrap()
    }

    #[tokio::test]
    async fn a_listed_device_key_unlocks_the_agent_with_the_wrapped_data_key_only() {
        let _guard = SEALED.lock().await;
        let (mine, other) = (key(), key());
        let dir = std::env::temp_dir().join(format!("mu-ios-unlock-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        sealed::init_recipients(&dir, &[mine.public_key().to_openssh().unwrap()]).unwrap();
        sealed::lock();
        let mut agent = Agent { home: dir.clone(), calls: Vec::new() };

        // A key the agent does not list is refused with the keys it accepts, and the agent stays locked.
        let err = unlock(&mut agent, &pem(&other)).await.unwrap_err().to_string();
        assert!(err.contains("not one that unlocks") && err.contains("SHA256:"), "{err}");
        assert!(!sealed::is_unlocked());
        assert_eq!(agent.calls, ["state_status", "state_wrapped"], "no key material was sent");

        assert_eq!(unlock(&mut agent, &pem(&mine)).await.unwrap(), Outcome::Unlocked);
        assert!(sealed::is_unlocked());
        assert_eq!(unlock(&mut agent, &pem(&mine)).await.unwrap(), Outcome::Open, "already open: nothing to do");
        sealed::lock();
        std::fs::remove_dir_all(dir).unwrap();
    }

    struct Raw;

    impl Calls for Raw {
        async fn call(&mut self, name: &str, _: Value) -> Result<Value> {
            match name {
                "state_status" => Ok(json!({"enabled": true, "initialised": true, "locked": true, "kind": "raw"})),
                other => bail!("unexpected call {other}"),
            }
        }
    }

    #[tokio::test]
    async fn configuration_keys_and_unavailable_state_calls_do_not_report_success() {
        let err = unlock(&mut Raw, &pem(&key())).await.unwrap_err().to_string();
        assert!(err.contains("own configuration"), "{err}");

        struct Old;
        impl Calls for Old {
            async fn call(&mut self, _: &str, _: Value) -> Result<Value> {
                bail!("unknown call")
            }
        }
        assert!(unlock(&mut Old, &pem(&key())).await.is_err());
    }
}
