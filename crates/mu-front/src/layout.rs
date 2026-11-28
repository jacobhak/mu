//! What laying a block out depends on besides the block.
use crate::style::Line;
use crate::text::highlight::Syntax;
use mu_base::chart::Chart;

/// Draws a chart into rows `width` columns wide. Only a UI that can draw charts fills it.
pub type ChartFn<'a> = &'a dyn Fn(&Chart, usize) -> Vec<Line>;

#[derive(Clone, Copy)]
pub struct LayoutCx<'a> {
    pub width: usize,
    /// Cut-offs (`… n more lines`) are lifted.
    pub expanded: bool,
    /// Cards sit on the recessed surface instead of the terminal's background.
    pub filled_cards: bool,
    /// The home directory, shown as `~` in paths.
    pub home: Option<&'a str>,
    /// The spinner glyph of running things.
    pub spin: char,
    pub chart: Option<ChartFn<'a>>,
    pub syntax: &'a Syntax,
}

impl<'a> LayoutCx<'a> {
    pub fn new(width: usize, syntax: &'a Syntax) -> Self {
        LayoutCx { width, expanded: false, filled_cards: false, home: None, spin: ' ', chart: None, syntax }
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
}
