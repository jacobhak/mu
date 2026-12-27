//! What laying a block out depends on besides the block.
use crate::github::RefSource;
use crate::style::Line;
use crate::text::highlight::Syntax;
use mu_base::chart::Chart;

/// Draws a chart into rows `width` columns wide. Only a UI that can draw charts fills it.
pub type ChartFn<'a> = &'a dyn Fn(&Chart, usize) -> Vec<Line>;
/// Draws a Mermaid diagram into rows fitted to `width` columns. `None` falls back to source.
pub type DiagramFn<'a> = &'a dyn Fn(&str, usize) -> Option<Vec<Line>>;

/// Where laying out cuts a long block off (`[display]` in the config); the defaults are what a
/// terminal has always shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The last lines of a bash card's output.
    pub bash_tail: usize,
    /// The last lines of a `write` or `edit` call's body while its arguments stream.
    pub stream_tail: usize,
    /// The lines of a plain text result.
    pub text_cut: usize,
    /// The lines of an error.
    pub error_lines: usize,
    /// The rows of a diff.
    pub diff_cut: usize,
    /// The last lines of a bash job's output under its row.
    pub job_tail: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { bash_tail: 10, stream_tail: 12, text_cut: 10, error_lines: 10, diff_cut: 40, job_tail: 8 }
    }
}

impl Limits {
    /// The defaults, with what `[display]` sets.
    pub fn of(d: &mu_base::config::MuDisplay) -> Limits {
        let base = Limits::default();
        Limits {
            bash_tail: d.bash_tail.unwrap_or(base.bash_tail),
            stream_tail: d.stream_tail.unwrap_or(base.stream_tail),
            text_cut: d.text_cut.unwrap_or(base.text_cut),
            error_lines: d.error_lines.unwrap_or(base.error_lines),
            diff_cut: d.diff_cut.unwrap_or(base.diff_cut),
            job_tail: d.job_tail.unwrap_or(base.job_tail),
        }
    }
}

#[derive(Clone, Copy)]
pub struct LayoutCx<'a> {
    pub width: usize,
    pub limits: Limits,
    /// Cut-offs (`… n more lines`) are lifted.
    pub expanded: bool,
    /// Cards sit on the recessed surface instead of the terminal's background.
    pub filled_cards: bool,
    /// The home directory, shown as `~` in paths.
    pub home: Option<&'a str>,
    /// The spinner glyph of running things.
    pub spin: char,
    pub chart: Option<ChartFn<'a>>,
    pub diagram: Option<DiagramFn<'a>>,
    pub syntax: &'a Syntax,
    /// What references (`#12`, a commit) in linked text resolve against; without it none is linked.
    pub refs: Option<&'a dyn RefSource>,
}

impl<'a> LayoutCx<'a> {
    pub fn new(width: usize, syntax: &'a Syntax) -> Self {
        LayoutCx {
            width,
            limits: Limits::default(),
            expanded: false,
            filled_cards: false,
            home: None,
            spin: ' ',
            chart: None,
            diagram: None,
            syntax,
            refs: None,
        }
    }

    pub fn limits(self, limits: Limits) -> Self {
        LayoutCx { limits, ..self }
    }

    pub fn expanded(self, expanded: bool) -> Self {
        LayoutCx { expanded, ..self }
    }

    pub fn filled_cards(self, filled_cards: bool) -> Self {
        LayoutCx { filled_cards, ..self }
    }

    pub fn home(self, home: Option<&'a str>) -> Self {
        LayoutCx { home, ..self }
    }

    pub fn spin(self, spin: char) -> Self {
        LayoutCx { spin, ..self }
    }

    pub fn chart(self, chart: ChartFn<'a>) -> Self {
        LayoutCx { chart: Some(chart), ..self }
    }

    pub fn diagram(self, diagram: DiagramFn<'a>) -> Self {
        LayoutCx { diagram: Some(diagram), ..self }
    }

    pub fn refs(self, refs: Option<&'a dyn RefSource>) -> Self {
        LayoutCx { refs, ..self }
    }
}
