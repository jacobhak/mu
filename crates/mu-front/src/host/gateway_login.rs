//! Signing in to the providers a gateway plugin serves (omp's or pi's): the plugin names the program, the UI
//! runs it on its terminal (so it must be the plugin's machine), and the plugin is told when it has exited.

use serde::{Deserialize, Serialize};

pub const GATEWAY_LOGINS: &str = "gateway_logins";
pub const GATEWAY_LOGIN: &str = "gateway_login";
pub const GATEWAY_LOGIN_DONE: &str = "gateway_login_done";

/// A provider the gateway plugin signs in to; without an `id`, the plugin's tool asks which.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoginRow {
    pub id: Option<String>,
    pub label: String,
}

/// The program to run on the terminal, and the environment it needs besides its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoginCommand {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_survive_a_round_trip() {
        let c = LoginCommand { argv: vec!["omp".into(), "login".into()], env: vec![("K".into(), "v".into())] };
        let back: LoginCommand = serde_json::from_value(serde_json::to_value(&c).unwrap()).unwrap();
        assert_eq!(back, c);
        let r = LoginRow { id: None, label: "Other".into() };
        let back: LoginRow = serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        assert_eq!(back, r);
    }
}
