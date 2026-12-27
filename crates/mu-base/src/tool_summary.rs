//! One-line description of a tool call.

use crate::text::truncate_text as trunc;
use serde_json::Value;

pub fn summary(name: &str, args: &Value) -> String {
    let first = |k: &str| args[k].as_str().and_then(|s| s.lines().next()).unwrap_or("");
    let s = match name {
        "read" | "write" | "set_cwd" => first("path"),
        "glob" | "grep" => first("pattern"),
        "edit" => first("input"),
        "bash" => first("command"),
        "job_cancel" if args["all"].as_bool() == Some(true) => "all",
        "job_cancel" => first("id"),
        "job_status" if args["id"].is_null() => "all",
        "job_status" => first("id"),
        "job_send" => {
            let id = first("id");
            return if args["urgent"].as_bool() == Some(true) { format!("{id} (urgent)") } else { trunc(id, 120) };
        }
        "wait" => {
            let ids: Vec<&str> = args["ids"].as_array().into_iter().flatten().filter_map(|i| i.as_str()).collect();
            return if ids.is_empty() { "any".into() } else { trunc(&ids.join(", "), 120) };
        }
        "web_search" => first("query"),
        "chart" => first("title"),
        "diagram" => first("title"),
        "present" => {
            let items: Vec<&str> = args["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|i| i["title"].as_str().and_then(|t| t.lines().next()))
                .collect();
            return trunc(&items.join(", "), 120);
        }
        "fetch" => first("url"),
        "review" => first("scope"),
        "task" => {
            let n = args["tasks"].as_array().map_or(0, |t| t.len());
            return format!("{n} subagent{}", if n == 1 { "" } else { "s" });
        }
        _ => "",
    };
    trunc(s, 120)
}
