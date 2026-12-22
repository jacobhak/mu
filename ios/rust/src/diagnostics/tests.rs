use super::*;
use crate::MobileClient;

fn host() -> std::sync::Arc<HostChannel> {
    MobileClient::sample_workspace().unwrap().open_host_channel("sample".into()).unwrap()
}

#[test]
fn diagnostics_name_the_host_its_findings_and_whether_github_is_reachable() {
    let d = host().diagnostics(Some("/work/orders".into())).unwrap();
    assert_eq!(d.wire, mu_base::wire::WIRE);
    assert_eq!(
        d.findings.iter().map(|f| f.severity).collect::<Vec<_>>(),
        [FindingSeverity::Warning, FindingSeverity::Info]
    );
    assert_eq!(d.findings[0].fix.len(), 1);
    assert!(d.github.signed_in && d.github.repo.as_deref() == Some("acme/orders"));
    assert!(d.files[0].shared && d.files[0].exists);
}

#[test]
fn a_hidden_configuration_value_arrives_as_hidden_with_no_text() {
    let c = host().config_inspect().unwrap();
    let all: Vec<&ConfigValue> = c.groups.iter().flat_map(|g| &g.values).collect();
    let key = all.iter().find(|v| v.key == "lab.api_key").unwrap();
    assert!(key.hidden && key.value.is_empty());
    let pat = all.iter().find(|v| v.key == "git.env.GITHUB_PAT").unwrap();
    assert!(pat.hidden && pat.value.is_empty());
    assert_eq!(all.iter().find(|v| v.key == "lab.key_env").unwrap().value, "\"LAB_KEY\"");
    assert_eq!(c.groups[0].name, "general");
}

#[test]
fn a_host_that_sends_the_hidden_note_as_a_value_is_still_shown_as_hidden() {
    let raw = serde_json::json!({
        "files": [], "warnings": [],
        "sections": [{"name": "web", "entries": [{"key": "api_key", "value": "hidden", "hidden": false, "scope": "shared"}]}]
    });
    let view: ConfigView = serde_json::from_value(raw).unwrap();
    let facts = config(view);
    assert!(facts.groups[0].values[0].hidden && facts.groups[0].values[0].value.is_empty());
}

#[test]
fn a_configuration_write_is_not_a_call_the_channel_carries() {
    assert!(host().call("config_edit".into(), "null".into()).is_err());
    assert!(host().call("config_set".into(), "null".into()).is_err());
}
