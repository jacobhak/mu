//! The `diagram` tool: the model sends Mermaid source, mu validates it and returns either a
//! one-line summary or a parse error so the model can self-correct; each UI draws it natively.

pub use mu_base::diagram::{Args, Diagram, MAX_SOURCE_BYTES, MAX_TITLE_CHARS, parse, resolve, validate};
use mu_base::tool::ToolOutput;
use serde_json::{Value, json};

pub fn description() -> &'static str {
    include_str!("../prompts/diagram-tool.md")
}

pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "source": {
                "type": "string",
                "maxLength": MAX_SOURCE_BYTES,
                "description": "Mermaid diagram source (e.g. flowchart, sequenceDiagram, stateDiagram-v2, classDiagram, erDiagram)"
            },
            "title": {
                "type": "string",
                "maxLength": MAX_TITLE_CHARS,
                "description": "Optional short title shown above the diagram"
            }
        },
        "required": ["source"]
    })
}

pub fn run(args: &Value) -> ToolOutput {
    match parse(args) {
        Ok(d) => ToolOutput::ok(d.summary()),
        Err(e) => ToolOutput::err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_diagram_returns_summary_and_invalid_returns_error() {
        let ok = run(&json!({"title": "Flow", "source": "flowchart LR\n  A --> B"}));
        assert!(!ok.is_error && ok.text.contains("flowchart") && ok.text.contains("\"Flow\""), "{}", ok.text);

        let bad = run(&json!({"source": "not mermaid"}));
        assert!(bad.is_error, "{}", bad.text);
    }
}
