//! Heavy multi-page transcript and streaming fixture for scroll-performance benchmarks.
//! Seeded only when `MU_DEMO_SCROLL_BENCH=1` is set in the environment.

use mu_base::events::{AgentEvent, Timing};
use mu_base::message::now_ms;
use mu_base::tool::ToolOutput;
use mu_base::wire::{SNAPSHOT_PAGE, SnapshotPage, compact_tools, to_line};
use serde_json::json;

use super::{Entry, Seed, Session, Step, TOOLBOX, Topic};

pub(super) const AGENT_ID: &str = "scroll-bench";
const PAGE_PREFIX: &str = "snapshot:scroll-bench:";
const TOOL_PREFIX: &str = "snapshot:scroll-bench:tool:";
const TOTAL_OLDER_PAGES: usize = 3;
const INITIAL_TURNS: usize = 8;
const PAGE_TURNS: usize = 15;

pub(super) fn enabled() -> bool {
    std::env::var("MU_DEMO_SCROLL_BENCH").as_deref() == Ok("1")
}

fn turn_blocks(index: usize, base_ms: i64) -> Vec<AgentEvent> {
    let prompt =
        format!("Bench turn {index}: inspect module_{index} layout, highlight paths, and summarize the table metrics.");
    let mut events = vec![AgentEvent::user_prompt(prompt)];

    let tool_id = format!("bench-tool-{index}");
    let mut call = vec![
        AgentEvent::ToolStart {
            id: tool_id.clone(),
            name: if index % 2 == 0 { "read" } else { "bash" }.into(),
            args: if index % 2 == 0 {
                json!({"path": format!("Sources/Module{index}/Renderer.swift")})
            } else {
                json!({"command": format!("rg -n 'layoutSubviews|reconfigureRows' ios/App/Sources/ # turn {index}")})
            },
            builtin: true,
        },
        AgentEvent::ToolEnd {
            id: tool_id.clone(),
            name: if index % 2 == 0 { "read" } else { "bash" }.into(),
            output: ToolOutput::ok(format!(
                "Sources/Module{index}/Renderer.swift:42: func configure(item: Row)\n\
                 Sources/Module{index}/Renderer.swift:88: textView.attributedText = rendered\n\
                 Sources/Module{index}/Renderer.swift:124: tableView.reconfigureRows(at: [path])\n\
                 Sources/Module{index}/Renderer.swift:161: caretRect(for: start)"
            )),
        },
        AgentEvent::Timing(Timing::Tool {
            id: tool_id.clone(),
            started_ms: base_ms,
            duration_ms: Some(180 + (index as u64 % 7) * 45),
        }),
    ];
    compact_tools(&mut call, |id, _| format!("{TOOL_PREFIX}{id}"));
    events.extend(call);

    let reply = match index % 4 {
        0 => format!(
            "## Turn {index}: Layout pass\n\n\
             Synthetic multi-block Markdown sample for batch {index} covering headings, inline code `measureRow_{index}`, \
             fenced Swift code, and a blockquote.\n\n\
             ```swift\n\
             func measureRow_{index}(_ cell: UITableViewCell, width: CGFloat) -> CGFloat {{\n\
                 let target = CGSize(width: width, height: UIView.layoutFittingCompressedSize.height)\n\
                 let fitted = cell.contentView.systemLayoutSizeFitting(\n\
                     target,\n\
                     withHorizontalFittingPriority: .required,\n\
                     verticalFittingPriority: .fittingSizeLevel\n\
                 )\n\
                 return ceil(fitted.height)\n\
             }}\n\
             ```\n\n\
             > Note: sample callout paragraph for turn {index} with inline `code` and emphasis."
        ),
        1 => format!(
            "### Turn {index}: Metrics table\n\n\
             Sample tabular breakdown for batch {index}:\n\n\
             | Scenario | p50 (ms) | p95 (ms) | Notes |\n\
             | --- | --- | --- | --- |\n\
             | Scroll back | 4.2 | 14.8 | Multi-page history |\n\
             | Streaming | 6.1 | 19.3 | Incremental tail deltas |\n\
             | Scroll forward | 3.4 | 11.7 | Mixed prose and tables |\n\n\
             - Item A for turn {index} with `inline_identifier`.\n\
             - Item B for turn {index} with **bold** and *italic* spans."
        ),
        2 => format!(
            "Turn {index} notes:\n\n\
             1. First numbered item describing synthetic workload step {index}.\n\
             2. Second numbered item referencing `bench_sample_{index}` and frame budgets.\n\
             3. Third numbered item with **8.33 ms** and **16.67 ms** reference targets.\n\n\
             ```rust\n\
             pub fn bench_sample_{index}(frames_ms: &[f64], budget_ms: f64) -> f64 {{\n\
                 frames_ms.iter().map(|&dt| (dt - budget_ms).max(0.0)).sum()\n\
             }}\n\
             ```"
        ),
        _ => format!(
            "Turn {index} summary: synthetic prose paragraph mixing inline `code_tokens`, punctuation, and multi-line wrapping \
             to exercise variable row heights across consecutive transcript turns during backward and forward scrolling."
        ),
    };
    events.push(AgentEvent::Text(reply));
    events.push(AgentEvent::BlockEnd);
    events
}

pub(super) fn session() -> Seed {
    let mut s = Session::new(AGENT_ID, "Benchmark transcript scrolling", TOOLBOX, "perf/scroll-bench", 30, Topic::Open);
    let now = now_ms();
    let total_turns = TOTAL_OLDER_PAGES * PAGE_TURNS + INITIAL_TURNS;
    let first_initial = total_turns - INITIAL_TURNS + 1;
    let blocks: Vec<Vec<AgentEvent>> = (first_initial..=total_turns)
        .map(|i| turn_blocks(i, now.saturating_sub(((total_turns - i) as i64) * 5_000)))
        .collect();
    let data = json!({
        "blocks": blocks,
        "earlier": format!("{PAGE_PREFIX}1"),
        "preview": format!("You: Bench turn {}: inspect module_{} layout.", first_initial - 1, first_initial - 1),
    });
    s.log.push(Entry {
        line: to_line(&mu_base::wire::AgentLine::Pushed { name: SNAPSHOT_PAGE.into(), data }),
        request: None,
    });
    (s, Vec::new())
}

pub(super) fn snapshot_page(upto: &str) -> Option<SnapshotPage> {
    let page_num: usize = upto.strip_prefix(PAGE_PREFIX)?.parse().ok()?;
    if page_num == 0 || page_num > TOTAL_OLDER_PAGES {
        return None;
    }
    let now = now_ms();
    let total_older = TOTAL_OLDER_PAGES * PAGE_TURNS;
    let end = total_older - (page_num - 1) * PAGE_TURNS;
    let start = end - PAGE_TURNS + 1;
    let blocks = (start..=end)
        .map(|i| turn_blocks(i, now.saturating_sub(((total_older + INITIAL_TURNS - i) as i64) * 5_000)))
        .collect();
    let earlier = (page_num < TOTAL_OLDER_PAGES).then(|| format!("{PAGE_PREFIX}{}", page_num + 1));
    Some(SnapshotPage { blocks, earlier, preview: None })
}

pub(super) fn tool_output(token: &str) -> Option<ToolOutput> {
    let id = token.strip_prefix(TOOL_PREFIX)?;
    Some(ToolOutput::ok(format!("Deferred output for {id}\nLine 2\nLine 3\nLine 4")))
}

/// Long multi-block Markdown response broken into ~100 streaming deltas for the streaming scroll benchmark.
pub(super) fn stream_steps() -> Vec<Step> {
    let body = "\
## Streaming scroll benchmark\n\n\
This response streams incrementally in small chunks to exercise `updateRows`, `reconfigureRows`, `Markdown.parts`, \
`UITextView.attributedText`, `SyntaxHighlighter.highlightCodeBlocks`, and `TranscriptCell.layoutSubviews` while the \
user is either following the tail or actively scrolling the transcript.\n\n\
### 1. Frame budget breakdown\n\n\
When a streaming delta arrives on the main queue, UIKit reconfigures the tail cell without animation. If the cell \
contains fenced code blocks, blockquotes, and tables, rebuilding the arranged subviews and recalculating `caretRect` \
geometry on every tick can stall both auto-follow and user pan gestures.\n\n\
```swift\n\
final class FrameBudgetProbe {\n\
    private var lastTarget: CFTimeInterval = 0\n\
    private var hitchesMs: Double = 0\n\
\n\
    func step(timestamp: CFTimeInterval, target: CFTimeInterval) {\n\
        guard lastTarget > 0 else {\n\
            lastTarget = target\n\
            return\n\
        }\n\
        let delta = (timestamp - lastTarget) * 1000.0\n\
        if delta > 8.33 {\n\
            hitchesMs += delta - 8.33\n\
        }\n\
        lastTarget = target\n\
    }\n\
}\n\
```\n\n\
### 2. Tabular payload\n\n\
| Column | Phase | Sample note |\n\
| --- | --- | --- |\n\
| `Markdown.parts` | Parse | Incremental block rendering |\n\
| `TranscriptCell` | Configure | Mixed prose, code, and table |\n\
| `SyntaxHighlighter` | Paint | Fenced Swift and Rust blocks |\n\
| `UITableView` | Scroll | Variable-height cells |\n\n\
> Synthetic callout block streamed after a Markdown table to exercise multi-part updates.\n\n\
```rust\n\
pub struct ScrollSummary {\n\
    pub frames: usize,\n\
    pub hitch_ms_per_s: f64,\n\
    pub main_turn_p95_ms: f64,\n\
    pub jump_count: usize,\n\
}\n\
```\n\n\
Done streaming benchmark payload.";

    let mut steps = Vec::new();
    let mut chunk = String::new();
    for word in body.split_inclusive(|c: char| c == ' ' || c == '\n') {
        chunk.push_str(word);
        if chunk.len() >= 22 {
            steps.push(Step::TextDelta(std::mem::take(&mut chunk)));
        }
    }
    if !chunk.is_empty() {
        steps.push(Step::TextDelta(chunk));
    }
    steps.push(Step::BlockEnd);
    steps
}
