//! How a diff's rows are shown: with whitespace-only edits hidden, and paired for two columns.

use mu_front::text::diffview::{Change, Unspaced, hide_whitespace};

use super::{DiffRow, DiffRowKind};

/// One row of the two-column view, as indices into the rows given. A hunk header or note fills both.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DiffRowPair {
    pub left: Option<u32>,
    pub right: Option<u32>,
}

/// Lines that differ only in whitespace become one unchanged line with both line numbers, so a comment on it
/// still anchors to the new side.
#[uniffi::export]
pub fn github_diff_hide_whitespace(rows: Vec<DiffRow>) -> Vec<DiffRow> {
    let lines: Vec<(Change, &str)> = rows
        .iter()
        .map(|r| {
            let change = match r.kind {
                DiffRowKind::Removed => Change::Removed,
                DiffRowKind::Added => Change::Added,
                _ => Change::Other,
            };
            (change, r.text.as_str())
        })
        .collect();
    hide_whitespace(&lines)
        .into_iter()
        .map(|u| match u {
            Unspaced::Row(i) => rows[i].clone(),
            Unspaced::Same { removed, added } => {
                DiffRow { kind: DiffRowKind::Context, old_line: rows[removed].old_line, ..rows[added].clone() }
            }
        })
        .collect()
}

#[uniffi::export]
pub fn github_diff_side_by_side(rows: Vec<DiffRow>) -> Vec<DiffRowPair> {
    let end = |mut i: usize, kind: DiffRowKind| {
        while i < rows.len() && rows[i].kind == kind {
            i += 1;
        }
        i
    };
    let at = |i: usize| u32::try_from(i).ok();
    let mut out = Vec::with_capacity(rows.len());
    let mut i = 0;
    while i < rows.len() {
        let added = end(i, DiffRowKind::Removed);
        let after = end(added, DiffRowKind::Added);
        if after == i {
            out.push(DiffRowPair { left: at(i), right: at(i) });
            i += 1;
            continue;
        }
        for k in 0..(added - i).max(after - added) {
            out.push(DiffRowPair {
                left: (i + k < added).then(|| at(i + k)).flatten(),
                right: (added + k < after).then(|| at(added + k)).flatten(),
            });
        }
        i = after;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::diff_rows;
    use super::*;

    type Line = (DiffRowKind, Option<u32>, Option<u32>);

    fn lines(rows: &[DiffRow]) -> Vec<Line> {
        rows.iter().filter(|r| r.kind != DiffRowKind::Hunk).map(|r| (r.kind, r.old_line, r.new_line)).collect()
    }

    #[test]
    fn whitespace_only_edits_keep_their_line_numbers_and_leave_real_edits() {
        use DiffRowKind::{Added, Context, Removed};
        let patch = "@@ -4,4 +9,5 @@\n-  let a = 1;\n-old();\n+let a = 1;\n+new();\n+extra();\n keep\n-x\n+x  \n@@ -40 +50 @@\n-fn f()  {\n+fn f() {";
        let shown = github_diff_hide_whitespace(diff_rows(patch));
        assert_eq!(
            lines(&shown),
            vec![
                (Removed, Some(5), None),
                (Context, Some(4), Some(9)),
                (Added, None, Some(10)),
                (Added, None, Some(11)),
                (Context, Some(6), Some(12)),
                (Context, Some(7), Some(13)),
                (Context, Some(40), Some(50)),
            ]
        );
        assert_eq!(shown[2].text, "let a = 1;", "the new text is shown");
    }

    #[test]
    fn two_columns_pair_each_removed_line_with_an_added_one() {
        let rows = diff_rows("@@ -1,3 +1,3 @@\n keep\n-a\n-b\n+c\n@@ -9 +9,2 @@\n+d\n e");
        let pairs: Vec<(Option<u32>, Option<u32>)> =
            github_diff_side_by_side(rows).into_iter().map(|p| (p.left, p.right)).collect();
        let both = |i| (Some(i), Some(i));
        assert_eq!(
            pairs,
            vec![both(0), both(1), (Some(2), Some(4)), (Some(3), None), both(5), (None, Some(6)), both(7)]
        );
    }
}
