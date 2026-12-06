//! The `chart` tool: the model hands over data and the UI draws it for the user. The data half
//! (arguments, validation, the resolved chart) lives in `mu_base::chart`; the model gets back only a
//! summary of what was shown.

pub use mu_base::chart::{Args, Chart, Kind, Series, parse, resolve, time_of};
use mu_base::chart::{MAX_BARS, MAX_HEIGHT, MAX_SERIES, MAX_VALUES, MIN_HEIGHT};
use mu_base::tool::ToolOutput;
use serde_json::{Value, json};

pub fn description() -> &'static str {
    include_str!("../prompts/chart-tool.md")
}

pub fn schema() -> Value {
    json!({"type":"object","properties":{
        "kind":{"type":"string","enum":["line","scatter","time","bar","spark"],
            "description":"line/scatter/time use `series`, bar uses `bars`, spark uses `values`"},
        "title":{"type":"string"},
        "series":{"type":"array","maxItems":MAX_SERIES,"items":{"type":"object","properties":{
            "name":{"type":"string"},
            "points":{"type":"array","items":{"type":"array","items":{"anyOf":[{"type":"number"},{"type":"string"}]},
                "minItems":2,"maxItems":2,
                "description":"[x, y]; for kind time x is unix seconds or an ISO 8601 date or timestamp string"}}},
            "required":["points"]}},
        "bars":{"type":"array","maxItems":MAX_BARS,"items":{"type":"object","properties":{
            "label":{"type":"string"},"value":{"type":"number","minimum":0}},"required":["label","value"]}},
        "values":{"type":"array","maxItems":MAX_VALUES,"items":{"type":"number"}},
        "height":{"type":"integer","minimum":MIN_HEIGHT,"maximum":MAX_HEIGHT,"description":"rows; default 12"}},
        "required":["kind"]})
}

pub fn run(a: Args) -> ToolOutput {
    match resolve(a) {
        Ok(c) => ToolOutput::ok(c.summary()),
        Err(e) => ToolOutput::err(format!("Invalid arguments for chart: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_is_what_the_model_sees() {
        let o = run(serde_json::from_value(json!({"kind":"spark","values":[1,2,3]})).unwrap());
        assert!(!o.is_error && o.text.contains("3 values, 1..3"), "{}", o.text);
    }

    #[test]
    fn every_array_in_schema_declares_items() {
        fn check(v: &Value, path: &str) {
            if let Some(obj) = v.as_object() {
                if obj.get("type").and_then(Value::as_str) == Some("array") {
                    assert!(obj.contains_key("items"), "array schema at {path} is missing `items`");
                }
                for (k, child) in obj {
                    check(child, &format!("{path}.{k}"));
                }
            } else if let Some(arr) = v.as_array() {
                for (i, child) in arr.iter().enumerate() {
                    check(child, &format!("{path}[{i}]"));
                }
            }
        }
        check(&schema(), "$");
    }
}
