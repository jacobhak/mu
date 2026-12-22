use crate::text::line::{self, Line, line_text, line_width};

/// A phone-sized terminal, a split pane, a classic 80 columns and a wide window.
pub(crate) const WIDTHS: [usize; 4] = [40, 60, 80, 120];

/// For a surface that sizes its own rows: none is wider than `width` columns.
pub(crate) fn assert_fits(what: &str, lines: &[Line], width: usize) {
    for (row, l) in lines.iter().enumerate() {
        let w = line_width(l);
        assert!(w <= width, "{what} at width {width}: row {row} is {w} columns wide: {:?}", line_text(l));
    }
}

/// Committed transcript lines can exceed the width until `Renderer::draw` wraps them.
pub(crate) fn assert_wraps_whole(what: &str, lines: &[Line], width: usize) {
    for (row, l) in lines.iter().enumerate() {
        let rows = line::wrap(l, width);
        assert_fits(what, &rows, width);
        let joined: String = rows.iter().map(line_text).collect();
        assert_eq!(joined, line_text(l), "{what} at width {width}: row {row} lost text when wrapped");
    }
}

/// `cursor` is zero-based `(row, column)`: a row of `lines` and a column on the screen.
pub(crate) fn assert_cursor_inside(what: &str, lines: &[Line], cursor: (usize, usize), width: usize) {
    assert!(cursor.0 < lines.len(), "{what} at width {width}: cursor row {} of {} rows", cursor.0, lines.len());
    assert!(cursor.1 < width, "{what} at width {width}: cursor column {}", cursor.1);
}
