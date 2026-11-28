//! `mu_front::unlock` against a real agent's sealed state: these tests reach the process-wide state key
//! (`set_wanted`, `SERIAL`), which the client crate does not have.

use base64::engine::general_purpose::STANDARD;
use mu_common::sealed::{self, init_recipients, lock};
use mu_front::host::state::{InitArgs, STATE_INIT, STATE_STATUS, STATE_UNLOCK, STATE_WRAPPED, UnlockArgs};
use mu_front::unlock::{Calls, Outcome, Terminal, public_key_path, settle};
use serde_json::{Value, json};
use ssh_key::LineEnding;
use ssh_key::private::Ed25519Keypair;
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;
use zeroize::Zeroizing;

use base64::Engine;

fn serial() -> MutexGuard<'static, ()> {
    let g = crate::run::state::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    lock();
    mu_tui::host::state::set_wanted(false);
    g
}

/// An agent's side over the sealed state of `home`, as the host calls answer.
struct Agent {
    home: mu_testutil::TempDir,
    calls: Vec<String>,
}

impl Calls for Agent {
    async fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
        self.calls.push(name.to_string());
        match name {
            STATE_STATUS => Ok(json!(mu_tui::host::state::status(&self.home))),
            STATE_WRAPPED => sealed::wrapped(&self.home).map(|w| json!(w)).map_err(|e| e.to_string()),
            STATE_UNLOCK => {
                let a: UnlockArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                let bytes: [u8; 32] = STANDARD.decode(a.dk).unwrap().try_into().unwrap();
                sealed::unlock_with_dk(&self.home, &sealed::Dk::from_bytes(bytes)).map_err(|e| e.to_string())?;
                Ok(Value::Null)
            }
            STATE_INIT => {
                let a: InitArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                sealed::init_recipients(&self.home, &a.recipients).map_err(|e| e.to_string())?;
                Ok(Value::Null)
            }
            _ => Err(format!("the host has no call {name}")),
        }
    }
}

#[derive(Default)]
struct Script {
    interactive: bool,
    said: Vec<String>,
    yes: bool,
    passphrases: Vec<&'static str>,
    asked: usize,
}

impl Terminal for Script {
    fn interactive(&self) -> bool {
        self.interactive
    }

    fn say(&mut self, text: &str) {
        self.said.push(text.to_string());
    }

    async fn confirm(&mut self, _: &str) -> bool {
        self.yes
    }

    async fn secret(&mut self, _: &str) -> Option<Zeroizing<String>> {
        self.asked += 1;
        (!self.passphrases.is_empty()).then(|| Zeroizing::new(self.passphrases.remove(0).to_string()))
    }
}

struct Keys {
    dir: mu_testutil::TempDir,
    private: PathBuf,
    public: String,
}

fn keys(seed: u8, passphrase: Option<&str>) -> Keys {
    let dir = mu_testutil::tmp();
    let key = ssh_key::PrivateKey::from(Ed25519Keypair::from_seed(&[seed; 32]));
    let public = key.public_key().to_openssh().unwrap();
    let stored = match passphrase {
        Some(p) => key.encrypt(&mut rand_core::OsRng, p).unwrap(),
        None => key,
    };
    let private = dir.join("id_ed25519");
    std::fs::write(&private, stored.to_openssh(LineEnding::LF).unwrap().as_bytes()).unwrap();
    std::fs::write(public_key_path(&private), format!("{public} test\n")).unwrap();
    Keys { dir, private, public }
}

fn agent(public: &str) -> Agent {
    let home = mu_testutil::tmp();
    mu_tui::host::state::set_wanted(true);
    init_recipients(&home, &[public.to_string()]).unwrap();
    lock();
    Agent { home, calls: Vec::new() }
}

fn run(agent: &mut Agent, key: Option<&Path>, term: &mut Script) -> Outcome {
    mu_testutil::block_on(settle(agent, key, term))
}

#[test]
fn a_locked_agent_is_unlocked_with_the_clients_key_without_a_prompt_when_the_key_has_no_passphrase() {
    let _g = serial();
    let k = keys(1, None);
    let mut a = agent(&k.public);
    let mut t = Script::default();
    assert_eq!(run(&mut a, Some(&k.private), &mut t), Outcome::Unlocked);
    assert!(sealed::is_unlocked());
    assert_eq!(t.asked, 0);
    assert_eq!(a.calls, [STATE_STATUS, STATE_WRAPPED, STATE_UNLOCK]);
    // An agent that is open asks nothing more.
    let mut again = Script::default();
    assert_eq!(run(&mut a, Some(&k.private), &mut again), Outcome::Open);
    let _ = std::fs::remove_dir_all(&k.dir);
}

#[test]
fn a_key_that_is_not_a_recipient_is_refused_naming_what_the_agent_accepts() {
    let _g = serial();
    let (good, other) = (keys(1, None), keys(2, None));
    let mut a = agent(&good.public);
    let mut t = Script::default();
    assert_eq!(run(&mut a, Some(&other.private), &mut t), Outcome::Pending);
    assert!(!sealed::is_unlocked());
    let said = t.said.join("\n");
    let fingerprint = &sealed::wrapped(&a.home).unwrap().entries[0].fingerprint;
    assert!(said.contains("not one of the keys") && said.contains(fingerprint.as_str()), "{said}");
    assert!(!a.calls.contains(&STATE_UNLOCK.to_string()));
}

#[test]
fn an_encrypted_key_asks_for_its_passphrase_and_a_wrong_one_is_refused() {
    let _g = serial();
    let k = keys(3, Some("hunter2"));
    let mut a = agent(&k.public);

    let mut wrong = Script { interactive: true, passphrases: vec!["a", "b", "c"], ..Default::default() };
    assert_eq!(run(&mut a, Some(&k.private), &mut wrong), Outcome::Pending);
    assert!(!sealed::is_unlocked());
    assert_eq!(wrong.asked, 3);
    assert!(wrong.said.iter().any(|s| s.contains("wrong passphrase")), "{:?}", wrong.said);

    let mut right = Script { interactive: true, passphrases: vec!["nope", "hunter2"], ..Default::default() };
    assert_eq!(run(&mut a, Some(&k.private), &mut right), Outcome::Unlocked);
    assert!(sealed::is_unlocked());

    lock();
    let mut quiet = Script::default();
    assert_eq!(run(&mut a, Some(&k.private), &mut quiet), Outcome::Pending, "a reconnect cannot ask");
    assert_eq!(quiet.asked, 0);
    assert!(quiet.said.join("\n").contains("terminal"), "{:?}", quiet.said);
}

#[test]
fn a_missing_key_file_leaves_the_agent_locked_with_a_message() {
    let _g = serial();
    let k = keys(1, None);
    let mut a = agent(&k.public);
    let mut t = Script { interactive: true, ..Default::default() };
    assert_eq!(run(&mut a, Some(Path::new("/nonexistent/id")), &mut t), Outcome::Pending);
    assert_eq!(run(&mut a, None, &mut Script::default()), Outcome::Pending);
    assert!(!sealed::is_unlocked());
}

#[test]
fn an_agent_with_no_state_key_is_set_up_for_the_clients_public_key_only_when_the_user_agrees() {
    let _g = serial();
    let k = keys(4, None);
    mu_tui::host::state::set_wanted(true);
    let mut a = Agent { home: mu_testutil::tmp(), calls: Vec::new() };
    let home = a.home.to_path_buf();

    let mut no = Script { interactive: true, ..Default::default() };
    assert_eq!(run(&mut a, Some(&k.private), &mut no), Outcome::Pending);
    assert!(!sealed::is_initialised(&home));
    assert!(no.said.join("\n").contains(&k.public), "the public key is shown");

    let mut quiet = Script::default();
    assert_eq!(run(&mut a, Some(&k.private), &mut quiet), Outcome::Pending, "a reconnect does not set up");
    assert!(!sealed::is_initialised(&home));

    let mut yes = Script { interactive: true, yes: true, ..Default::default() };
    assert_eq!(run(&mut a, Some(&k.private), &mut yes), Outcome::Initialised);
    assert!(sealed::is_initialised(&home) && sealed::is_unlocked());
    assert_eq!(sealed::wrapped(&home).unwrap().entries[0].key, format!("{} test", k.public).trim());
}

#[test]
fn an_agent_with_no_encryption_asks_nothing() {
    let _g = serial();
    let mut t = Script { interactive: true, ..Default::default() };
    let mut plain = Agent { home: mu_testutil::tmp(), calls: Vec::new() };
    assert_eq!(run(&mut plain, None, &mut t), Outcome::Open);
    assert!(t.said.is_empty());
}
