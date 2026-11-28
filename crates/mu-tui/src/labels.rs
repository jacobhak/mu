//! Display words for provider data, shared by the terminal UI and the `mu providers` commands.

pub use mu_base::custom::cost_summary;
use mu_provider::provider::custom::KeyState;

/// The short word picker rows and status lines show for a credential's state.
pub fn key_state_word(state: KeyState) -> &'static str {
    match state {
        KeyState::NotNeeded => "no auth",
        KeyState::Saved => "key",
        KeyState::Disabled => "key not for chat",
        KeyState::Missing => "key missing",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_states_have_words() {
        assert_eq!(key_state_word(KeyState::Missing), "key missing");
        assert_eq!(key_state_word(KeyState::Saved), "key");
    }
}
