use super::local::Registry;
use super::ready;
use mu_base::config::{Configs, Edit, Setting, edit_config};
use mu_common::paths::Home;
use mu_front::host::agent_defaults::{AGENT_DEFAULTS, AgentDefaults, Change, SET_AGENT_DEFAULT};

pub(super) fn register(r: &mut Registry) {
    r.add(AGENT_DEFAULTS, |_, args| ready(args, |(): ()| Ok(read(&Home::from_env()))));
    r.add(SET_AGENT_DEFAULT, |_, args| ready(args, |change: Change| write(&Home::from_env(), change)));
}

fn read(home: &Home) -> AgentDefaults {
    let config = Configs::load_in(home);
    let agent = config.mu.agent;
    let compact = config.mu.autocompact;
    let mut warnings = Vec::new();
    if config.warnings.iter().any(|w| w.contains("[agent]")) || agent.idle_stop_duration().is_err() {
        warnings.push("Check [agent] in config.toml: some settings are invalid or were ignored.".into());
    }
    if config.warnings.iter().any(|w| w.contains("[autocompact]")) {
        warnings.push("Check [autocompact] in config.toml: some settings are invalid or were ignored.".into());
    }
    AgentDefaults {
        idle_stop: agent.idle_stop_duration().ok().flatten().and(agent.idle_stop),
        approval_timeout: agent.approval_timeout,
        compact_after_idle: compact.after_idle().and(compact.after_idle),
        compact_min_tokens: compact.min_tokens,
        warnings,
    }
}

fn write(home: &Home, change: Change) -> Result<(), String> {
    let change = change.validated()?;
    let (table, key, value) = match &change {
        Change::IdleStop(s) => ("agent", "idle_stop", Setting::Str(s)),
        Change::ApprovalTimeout(n) => ("agent", "approval_timeout", Setting::Int(*n as i64)),
        Change::CompactAfterIdle(s) => ("autocompact", "after_idle", Setting::Str(s)),
        Change::CompactMinTokens(n) => ("autocompact", "min_tokens", Setting::Int(*n as i64)),
    };
    edit_config(&home.config_path(), &[Edit { table: &[table], key, value: Some(value) }])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_only_the_bound_profile_and_can_disable_inherited_durations() {
        let dir = std::env::temp_dir().join(format!("mu-agent-defaults-{}", std::process::id()));
        let shared = Home::at(&dir);
        let profile = shared.clone().with_profile(Some("mobile".into()));
        let base = "[agent]\nidle_stop = '10m'\napproval_timeout = 30\n[autocompact]\nafter_idle = '4m'\n";
        let own = "[agent]\n# leave alone\nnotify_command = 'example'\n";
        std::fs::create_dir_all(profile.profile_home()).unwrap();
        std::fs::write(shared.config_path(), base).unwrap();
        std::fs::write(profile.config_path(), own).unwrap();
        let before = read(&profile);
        assert_eq!(before.idle_stop.as_deref(), Some("10m"));
        assert_eq!(before.compact_after_idle.as_deref(), Some("4m"));
        assert!(write(&profile, Change::IdleStop("soon".into())).is_err());
        assert!(write(&profile, Change::CompactMinTokens(u64::MAX)).is_err());
        assert_eq!(std::fs::read_to_string(profile.config_path()).unwrap(), own);
        write(&profile, Change::IdleStop(" off ".into())).unwrap();
        write(&profile, Change::CompactAfterIdle("OFF".into())).unwrap();
        write(&profile, Change::ApprovalTimeout(75)).unwrap();
        write(&profile, Change::CompactMinTokens(100_000)).unwrap();
        assert_eq!(
            read(&profile),
            AgentDefaults {
                idle_stop: None,
                approval_timeout: 75,
                compact_after_idle: None,
                compact_min_tokens: 100_000,
                warnings: vec![],
            }
        );
        assert_eq!(std::fs::read_to_string(shared.config_path()).unwrap(), base);
        assert!(std::fs::read_to_string(profile.config_path()).unwrap().contains(own));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
