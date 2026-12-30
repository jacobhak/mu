/// Which Antigravity quota group serves a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AntigravityGroup {
    /// Gemini and orchestrator models.
    Gemini,
    /// Claude and GPT models.
    ThirdParty,
}

impl AntigravityGroup {
    pub fn of_model(wire_id: &str) -> Self {
        let id = wire_id.to_ascii_lowercase();
        if id.starts_with("claude") || id.starts_with("gpt") { Self::ThirdParty } else { Self::Gemini }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Gemini => "gemini",
            Self::ThirdParty => "3p",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [Self::Gemini, Self::ThirdParty].into_iter().find(|group| group.id() == id)
    }
}
