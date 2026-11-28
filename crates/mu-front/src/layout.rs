//! What laying a block out depends on besides the block.
use crate::text::highlight::Syntax;

#[derive(Clone, Copy)]
pub struct LayoutCx<'a> {
    pub width: usize,
    /// Cut-offs (`… n more lines`) are lifted.
    pub expanded: bool,
    pub syntax: &'a Syntax,
}

impl<'a> LayoutCx<'a> {
    pub fn new(width: usize, syntax: &'a Syntax) -> Self {
        LayoutCx { width, expanded: false, syntax }
    }

    pub fn expanded(self, expanded: bool) -> Self {
        LayoutCx { expanded, ..self }
    }
}
