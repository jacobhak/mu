//! Mermaid diagrams as neutral `Line`s for the terminal: Unicode box-drawing via `mu_base::diagram`,
//! with box borders and arrows styled in theme roles so labels stand out.

use mu_front::style::{Line, Role, Span};

fn is_box_or_arrow(c: char) -> bool {
    matches!(c, '─'..='╿' | '◀' | '▶' | '▲' | '▼' | '◄' | '►' | '↑' | '↓' | '←' | '→' | '↔' | '↕')
}

fn style_line(raw: &str) -> Line {
    let mut spans = Vec::new();
    let mut cur = String::new();
    let mut cur_role: Option<Role> = None;
    for ch in raw.chars() {
        let role = if is_box_or_arrow(ch) { Some(Role::Line) } else { None };
        if role != cur_role && !cur.is_empty() {
            let text = std::mem::take(&mut cur);
            spans.push(match cur_role {
                Some(r) => Span::new(text).fg(r),
                None => Span::new(text),
            });
        }
        cur_role = role;
        cur.push(ch);
    }
    if !cur.is_empty() {
        spans.push(match cur_role {
            Some(r) => Span::new(cur).fg(r),
            None => Span::new(cur),
        });
    }
    spans
}

/// Renders Mermaid `source` into Unicode lines fitted to `width` columns; `None` on parse failure.
pub fn render(source: &str, width: usize) -> Option<Vec<Line>> {
    let rendered = mu_base::diagram::render_unicode(source, width).ok()?;
    Some(rendered.lines().map(style_line).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(lines: &[Line]) -> String {
        lines.iter().map(|l| l.iter().map(|s| s.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn flowchart_renders_unicode_with_styled_borders() {
        let rows = render("flowchart LR\n  A[Client] --> B[Server]", 80).expect("valid diagram");
        let text = plain(&rows);
        assert!(text.contains("Client") && text.contains("Server"), "{text}");
        assert!(
            rows.iter().flat_map(|l| l.iter()).any(|s| s.fg == Some(Role::Line)),
            "box-drawing characters should use Role::Line"
        );
    }

    #[test]
    fn invalid_mermaid_returns_none() {
        assert!(render("not a valid mermaid diagram", 80).is_none());
    }
}
