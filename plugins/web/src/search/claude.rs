use super::{MAX_REPLY, Params, SearchResponse, Source, dedupe_push};
use serde_json::Value;
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

pub(super) async fn search(cfg: &Value, p: &Params<'_>) -> Result<SearchResponse, String> {
    let dir = tempfile::tempdir().map_err(|e| format!("Cannot create search directory: {e}"))?;
    let mut cmd = Command::new(cfg["command"].as_str().ok_or("Missing Claude Code command")?);
    if let Some(path) = cfg["configDir"].as_str() {
        cmd.env("CLAUDE_CONFIG_DIR", path);
    }
    let mut child = cmd
        .current_dir(dir.path())
        .env("PWD", dir.path())
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("ANTHROPIC_AUTH_TOKEN")
        .env_remove("ANTHROPIC_BASE_URL")
        .env_remove("CLAUDE_CODE_USE_BEDROCK")
        .env_remove("CLAUDE_CODE_USE_VERTEX")
        .env_remove("CLAUDE_CODE_USE_FOUNDRY")
        .args([
            "-p",
            "--model",
            "haiku",
            "--tools",
            "WebSearch",
            "--allowedTools",
            "WebSearch",
            "--safe-mode",
            "--setting-sources=",
            "--strict-mcp-config",
            "--disable-slash-commands",
            "--no-session-persistence",
            "--permission-mode",
            "dontAsk",
            "--permission-prompts",
            "none",
            "--output-format",
            "stream-json",
            "--verbose",
            "--max-turns",
            "3",
            "--system-prompt",
            "Use WebSearch for the supplied query. Answer briefly from the results, citing source URLs.",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Cannot start Claude Code: {e}"))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut stdout = child.stdout.take().expect("piped stdout").take(MAX_REPLY as u64 + 1);
    let mut bytes = Vec::new();
    let prompt = format!("Search for up to {} sources. Query: {}", p.limit, p.dated_query());
    tokio::try_join!(async move { stdin.write_all(prompt.as_bytes()).await }, stdout.read_to_end(&mut bytes))
        .map_err(|e| format!("Claude Code search failed: {e}"))?;
    if bytes.len() > MAX_REPLY {
        return Err("Claude Code search response too large".into());
    }
    let status = child.wait().await.map_err(|e| e.to_string())?;
    let response = parse(&bytes, p.limit)?;
    if !status.success() {
        return Err("Claude Code exited unsuccessfully after searching.".into());
    }
    Ok(response)
}

fn parse(bytes: &[u8], limit: usize) -> Result<SearchResponse, String> {
    let mut out = SearchResponse::default();
    for event in serde_json::Deserializer::from_slice(bytes).into_iter::<Value>() {
        let event = event.map_err(|_| "Claude Code returned invalid search data")?;
        match event["type"].as_str() {
            Some("user") => {
                let result = &event["tool_use_result"];
                if result["searchCount"].as_u64().unwrap_or_default() == 0 {
                    continue;
                }
                if let Some(q) = result["query"].as_str() {
                    out.queries.push(q.into());
                }
                for block in result["results"].as_array().into_iter().flatten() {
                    for link in block["content"].as_array().into_iter().flatten() {
                        let Some(url) = link["url"].as_str() else { continue };
                        if out.sources.len() >= limit
                            || !url::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
                        {
                            continue;
                        }
                        dedupe_push(
                            &mut out.sources,
                            Source {
                                title: link["title"].as_str().unwrap_or(url).into(),
                                url: url.into(),
                                snippet: None,
                                published: None,
                            },
                        );
                    }
                }
            }
            Some("result") => {
                if event["subtype"] != "success" || event["is_error"] != false {
                    let detail = event["result"].as_str().unwrap_or_default();
                    if detail.starts_with("You've hit your weekly limit")
                        || detail.starts_with("You've hit your 5-hour limit")
                        || detail.starts_with("API Error: 429")
                        || detail == "rate_limit_error"
                    {
                        return Err("Claude Code search reached its rate limit. Check /usage or choose another backend in /web.".into());
                    }
                    return Err("Claude Code search failed. Check your CLI login and quota.".into());
                }
                out.answer = event["result"].as_str().filter(|s| !s.trim().is_empty()).map(String::from);
            }
            _ => {}
        }
    }
    if out.answer.is_none() || out.sources.is_empty() {
        return Err(
            "Claude Code did not return both an answer and WebSearch sources. Check your CLI version, login and quota."
                .into(),
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"Answer"}"#;
    const SEARCH: &str = r#"{"type":"user","tool_use_result":{"query":"rust","searchCount":1,"results":[{"content":[{"title":"Rust","url":"https://rust-lang.org"},{"url":"https://docs.rs"}]},"summary"]}}"#;

    #[tokio::test]
    async fn search_runs_only_websearch_in_an_empty_directory_with_the_selected_login() {
        let dir = tempfile::tempdir().unwrap();
        let cli = dir.path().join("fake-claude");
        let script = format!(
            r#"#!/bin/sh
set -eu
[ "$CLAUDE_CONFIG_DIR/fake-claude" = "$0" ]
[ -z "$(ls -A)" ]
case " $* " in
    *' --tools WebSearch --allowedTools WebSearch '*' --strict-mcp-config '*' --no-session-persistence '*) ;;
    *) exit 1 ;;
esac
input=$(cat)
case "$input" in *'up to 1 sources. Query: rust after:'*) ;; *) exit 1 ;; esac
printf '%s\n' '{SEARCH}' '{ANSWER}'
"#
        );
        mu_testutil::write_executable(&cli, script);
        let cfg = serde_json::json!({"command":cli, "configDir":dir.path()});
        let p = Params { query: "rust", limit: 1, recency: Some("week") };
        assert_eq!(search(&cfg, &p).await.unwrap().sources[0].title, "Rust");
    }

    #[test]
    fn reports_quota_without_echoing_cli_output() {
        let error = br#"{"type":"result","is_error":true,"result":"You've hit your weekly limit - resets Monday"}"#;
        let msg = parse(error, 1).unwrap_err();
        assert!(msg.contains("rate limit") && !msg.contains("Monday"));
    }

    #[test]
    fn requires_both_completed_search_and_answer() {
        assert!(parse(ANSWER.as_bytes(), 1).is_err());
        assert!(parse(SEARCH.as_bytes(), 1).is_err());
        let r = parse(format!("{SEARCH}\n{ANSWER}").as_bytes(), 1).unwrap();
        assert_eq!(r.answer.as_deref(), Some("Answer"));
        assert_eq!(r.queries, ["rust"]);
        assert_eq!(r.sources.len(), 1);
        assert_eq!(r.sources[0].url, "https://rust-lang.org");
    }
}
