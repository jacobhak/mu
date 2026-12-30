//! `mu push`: the one-shot SSH form of the push broker's account calls (`enroll`, `refresh`, `pair`, `remove`, `resolve`).
//! It reads exactly one JSON line from stdin and prints the broker's one-line JSON response.
use anyhow::{Result, anyhow, bail};
use serde_json::{Map, Value, json};
use std::io::{BufRead, Read};
use uuid::Uuid;

/// Longest request line: a registration, an event and a token of at most `MAX_TOKEN` hex digits fit well within it.
const MAX_LINE: u64 = 1024;
const MAX_TOKEN: usize = 200;

pub fn run() -> Result<i32> {
    let result = read_request(&mut std::io::stdin().lock()).and_then(|(op, body)| {
        let mut resp = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(crate::push::post(op, &body))?;
        if op == "pair"
            && let Value::Object(map) = &mut resp
            && !map.contains_key("url")
            && let Ok(base) = std::env::var("MU_PUSH_URL")
        {
            map.insert("url".into(), Value::String(base.trim_end_matches('/').to_owned()));
        }
        Ok(resp)
    });
    match result {
        Ok(v) => {
            println!("{v}");
            Ok(0)
        }
        Err(e) => {
            eprintln!("mu push: {e:#}");
            Ok(1)
        }
    }
}

/// Reads and validates the single request line; the errors never quote the input.
fn read_request(input: &mut impl BufRead) -> Result<(&'static str, Value)> {
    let mut line = Vec::new();
    let n = input.by_ref().take(MAX_LINE + 1).read_until(b'\n', &mut line)?;
    if n == 0 {
        bail!("no request on stdin");
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    } else if n as u64 > MAX_LINE {
        bail!("request line is too long");
    }
    if line.len() as u64 > MAX_LINE {
        bail!("request line is too long");
    }
    let mut rest = Vec::new();
    input.by_ref().take(1).read_to_end(&mut rest)?;
    if !rest.is_empty() {
        bail!("expected exactly one request line");
    }
    let value: Value = serde_json::from_slice(&line).map_err(|_| anyhow!("request is not valid JSON"))?;
    parse(value)
}

fn parse(value: Value) -> Result<(&'static str, Value)> {
    let Value::Object(mut obj) = value else { bail!("request must be a JSON object") };
    let op = match obj.remove("op") {
        Some(Value::String(s)) => s,
        _ => bail!("request needs a string `op`"),
    };
    let (op, fields): (&'static str, &[&str]) = match op.as_str() {
        "enroll" => ("enroll", &["registration", "token"]),
        "refresh" => ("refresh", &["registration", "token"]),
        "pair" => ("pair", &["registration"]),
        "remove" => ("remove", &["registration"]),
        "resolve" => ("resolve", &["registration", "event"]),
        _ => bail!("unsupported op"),
    };
    let mut body = Map::new();
    for &f in fields {
        let Some(Value::String(s)) = obj.remove(f) else { bail!("`{f}` must be a string") };
        let checked = match f {
            "token" => token(&s)?,
            _ => uuid4(f, &s)?,
        };
        body.insert(f.to_string(), json!(checked));
    }
    if !obj.is_empty() {
        bail!("unexpected field in request");
    }
    Ok((op, Value::Object(body)))
}

fn uuid4(field: &str, s: &str) -> Result<String> {
    match Uuid::parse_str(s) {
        Ok(u) if u.get_version_num() == 4 => Ok(u.hyphenated().to_string()),
        _ => bail!("`{field}` must be a UUIDv4"),
    }
}

fn token(s: &str) -> Result<String> {
    if s.is_empty() || s.len() > MAX_TOKEN || !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("`token` must be an even-length hex string of at most {MAX_TOKEN} digits");
    }
    Ok(s.to_ascii_lowercase())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const R: &str = "6f1f3a52-5c0e-4a8e-9d0b-2f4f6d1f0a11";
    const E: &str = "0b1c2d3e-4f50-4162-8374-95a6b7c8d9e0";

    fn req(s: &str) -> Result<(&'static str, Value)> {
        read_request(&mut std::io::Cursor::new(s.as_bytes().to_vec()))
    }

    #[test]
    fn accepts_each_op_with_exactly_its_fields() {
        let (op, b) = req(&format!(r#"{{"op":"enroll","registration":"{R}","token":"ABCD12"}}"#)).unwrap();
        assert_eq!((op, b), ("enroll", json!({"registration": R, "token": "abcd12"})));
        let (op, b) = req(&format!("{{\"op\":\"refresh\",\"registration\":\"{R}\",\"token\":\"00ff\"}}\n")).unwrap();
        assert_eq!((op, b), ("refresh", json!({"registration": R, "token": "00ff"})));
        let (op, b) = req(&format!(r#"{{"op":"pair","registration":"{R}"}}"#)).unwrap();
        assert_eq!((op, b), ("pair", json!({"registration": R})));
        let (op, b) = req(&format!(r#"{{"op":"remove","registration":"{R}"}}"#)).unwrap();
        assert_eq!((op, b), ("remove", json!({"registration": R})));
        let (op, b) = req(&format!(r#"{{"op":"resolve","registration":"{R}","event":"{E}"}}"#)).unwrap();
        assert_eq!((op, b), ("resolve", json!({"registration": R, "event": E})));
    }

    #[test]
    fn rejects_unknown_ops_missing_and_extra_fields() {
        assert!(req(&format!(r#"{{"op":"publish","registration":"{R}"}}"#)).is_err());
        assert!(req(r#"{"op":"enroll"}"#).is_err());
        assert!(req(&format!(r#"{{"op":"remove","registration":"{R}","token":"00"}}"#)).is_err());
        assert!(req(&format!(r#"{{"op":"remove","registration":"{R}","x":1}}"#)).is_err());
        assert!(req(&format!(r#"{{"registration":"{R}"}}"#)).is_err());
        assert!(req(r#"{"op":"remove","registration":{"a":1}}"#).is_err());
        assert!(req("[]").is_err());
        assert!(req("not json").is_err());
    }

    #[test]
    fn rejects_bad_ids_and_tokens() {
        let v7 = "0190f0a0-0000-7000-8000-000000000000";
        assert!(req(&format!(r#"{{"op":"remove","registration":"{v7}"}}"#)).is_err());
        assert!(req(r#"{"op":"remove","registration":"nope"}"#).is_err());
        for t in ["", "abc", "zz", &"a".repeat(MAX_TOKEN + 2)] {
            assert!(req(&format!(r#"{{"op":"enroll","registration":"{R}","token":"{t}"}}"#)).is_err(), "{t}");
        }
    }

    #[test]
    fn input_is_exactly_one_bounded_line() {
        let ok = format!(r#"{{"op":"remove","registration":"{R}"}}"#);
        assert!(req("").is_err());
        assert!(req("\n").is_err());
        assert!(req(&format!("{ok}\n{ok}\n")).is_err());
        assert!(req(&format!("{ok}\n\n")).is_err());
        assert!(req(&format!("{ok}{}", " ".repeat(MAX_LINE as usize))).is_err());
        assert!(req(&format!("{ok}{}\n", " ".repeat(MAX_LINE as usize))).is_err());
    }

    #[test]
    fn errors_do_not_echo_the_input() {
        let secret = "deadbeefsecretvalue";
        for input in [
            format!(r#"{{"op":"enroll","registration":"{R}","token":"{secret}"}}"#),
            format!(r#"{{"op":"{secret}"}}"#),
            format!(r#"{{"op":"remove","registration":"{R}","{secret}":1}}"#),
            secret.to_string(),
        ] {
            let e = format!("{:#}", req(&input).unwrap_err());
            assert!(!e.contains(secret), "{e}");
        }
    }
}
