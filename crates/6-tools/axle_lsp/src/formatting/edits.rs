//! From a formatted text to the minimal LSP edits that reach it.
//!
//! `axle_fmt::line_diff` scripts the per-line change; consecutive changed lines
//! form one [`Hunk`], and each hunk becomes one `TextEdit`. Hunk boundaries are
//! byte offsets into the *buffer*, converted to UTF-16 positions through the
//! same rope the client's positions are read against, so a line holding
//! non-ASCII text or a CRLF terminator is addressed in the client's units.
//!
//! Entry: the buffer text and its formatted twin. Exit: edits whose application
//! to the buffer yields the formatted text (all hunks) or the formatted text of
//! the touched region (a selection).

use std::ops::Range;

use ropey::Rope;
use tower_lsp::lsp_types::{Position, TextEdit};

use axle_fmt::{line_diff, DiffLineKind};

use super::request::FormatRefusal;
use crate::session::conversions::LspLines;

/// One run of changed lines: the bytes it replaces in the buffer and the bytes
/// that replace them in the formatted text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hunk {
    pub(crate) before: Range<usize>,
    pub(crate) after: Range<usize>,
}

/// The hunks that turn `before` into `after`, in buffer order.
pub(crate) fn hunks_between(before: &str, after: &str) -> Vec<Hunk> {
    let mut before_lines = before.split_inclusive('\n');
    let mut after_lines = after.split_inclusive('\n');
    let (mut before_at, mut after_at) = (0usize, 0usize);
    let mut open: Option<Hunk> = None;
    let mut hunks = Vec::new();
    for line in line_diff(before, after) {
        match line.kind {
            DiffLineKind::Keep => {
                hunks.extend(open.take());
                before_at += before_lines.next().map_or(0, str::len);
                after_at += after_lines.next().map_or(0, str::len);
            }
            DiffLineKind::Removed => {
                let hunk = open.get_or_insert(Hunk {
                    before: before_at..before_at,
                    after: after_at..after_at,
                });
                before_at += before_lines.next().map_or(0, str::len);
                hunk.before.end = before_at;
            }
            DiffLineKind::Added => {
                let hunk = open.get_or_insert(Hunk {
                    before: before_at..before_at,
                    after: after_at..after_at,
                });
                after_at += after_lines.next().map_or(0, str::len);
                hunk.after.end = after_at;
            }
        }
    }
    hunks.extend(open);
    hunks
}

impl Hunk {
    /// Whether the hunk belongs to `selection`, a byte range of the buffer, or
    /// to the whole-document request (`None`), which holds every hunk.
    ///
    /// A hunk that replaces bytes belongs when those bytes overlap the
    /// selection, both ends half-open: a hunk ending where the selection begins
    /// is the previous line's, and one starting where it ends is the next
    /// line's. An empty selection (a caret) holds the one hunk whose bytes
    /// contain it. A pure insertion replaces nothing, so it belongs at any
    /// point of the selection, ends included.
    pub(super) fn belongs_to(&self, selection: Option<&Range<usize>>) -> bool {
        let Some(selection) = selection else {
            return true;
        };
        match (self.before.is_empty(), selection.is_empty()) {
            (true, _) => selection.start <= self.before.start && self.before.start <= selection.end,
            (false, true) => {
                self.before.start <= selection.start && selection.start < self.before.end
            }
            (false, false) => {
                self.before.start < selection.end && selection.start < self.before.end
            }
        }
    }

    /// The edit that replaces this hunk's bytes of the buffer `rope` holds with
    /// the matching bytes of `formatted`.
    pub(super) fn text_edit(
        &self,
        rope: &Rope,
        formatted: &str,
    ) -> Result<TextEdit, FormatRefusal> {
        let start = position_of(rope, self.before.start)?;
        let end = position_of(rope, self.before.end)?;
        let new_text = formatted
            .get(self.after.clone())
            .ok_or(FormatRefusal::EditOutsideDocument)?;
        Ok(TextEdit {
            range: tower_lsp::lsp_types::Range { start, end },
            new_text: new_text.to_string(),
        })
    }
}

/// The editor position (UTF-16 column) of a byte offset of the buffer.
fn position_of(rope: &Rope, byte: usize) -> Result<Position, FormatRefusal> {
    let place = || -> Option<Position> {
        let char_idx = rope.try_byte_to_char(byte).ok()?;
        let (line, line_bytes) = LspLines::containing(rope, byte)?;
        let line_start = rope.try_byte_to_char(line_bytes.start).ok()?;
        let column = rope
            .try_char_to_utf16_cu(char_idx)
            .ok()?
            .checked_sub(rope.try_char_to_utf16_cu(line_start).ok()?)?;
        Some(Position::new(
            u32::try_from(line).ok()?,
            u32::try_from(column).ok()?,
        ))
    };
    place().ok_or(FormatRefusal::EditOutsideDocument)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: &str = "a\nb\nc\nd\n";

    fn touching(hunks: Vec<Hunk>, selection: &Range<usize>) -> Vec<Hunk> {
        hunks
            .into_iter()
            .filter(|hunk| hunk.belongs_to(Some(selection)))
            .collect()
    }

    #[test]
    fn test_hunks_between_one_changed_line_is_one_hunk() {
        let hunks = hunks_between(BEFORE, "a\nB\nc\nd\n");
        assert_eq!(
            hunks,
            vec![Hunk {
                before: 2..4,
                after: 2..4
            }]
        );
    }

    #[test]
    fn test_hunks_between_separate_changes_are_separate_hunks() {
        let hunks = hunks_between(BEFORE, "A\nb\nc\nD\n");
        assert_eq!(hunks.len(), 2);
    }

    #[test]
    fn test_hunks_between_added_final_newline_replaces_last_line() {
        let hunks = hunks_between("a\nb", "a\nb\n");
        assert_eq!(
            hunks,
            vec![Hunk {
                before: 2..3,
                after: 2..4
            }]
        );
    }

    #[test]
    fn test_touching_keeps_only_hunks_meeting_the_selection() {
        let hunks = hunks_between(BEFORE, "A\nb\nc\nD\n");
        let kept = touching(hunks, &(0..1));
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].before.start, 0);
    }

    #[test]
    fn test_belongs_to_whole_document_holds_every_hunk() {
        let hunks = hunks_between(BEFORE, "A\nb\nc\nD\n");
        assert!(hunks.iter().all(|hunk| hunk.belongs_to(None)));
    }

    #[test]
    fn test_text_edit_replaces_the_hunk_bytes_with_the_formatted_bytes() {
        let rope = Rope::from_str(BEFORE);
        let formatted = "a\nB\nc\nd\n";
        let hunk = Hunk {
            before: 2..4,
            after: 2..4,
        };
        let edit = hunk.text_edit(&rope, formatted).expect("inside the buffer");
        assert_eq!(edit.new_text, "B\n");
        assert_eq!(edit.range.start, Position::new(1, 0));
        assert_eq!(edit.range.end, Position::new(2, 0));
    }

    #[test]
    fn test_text_edit_refuses_a_hunk_past_the_formatted_text() {
        let rope = Rope::from_str(BEFORE);
        let hunk = Hunk {
            before: 2..4,
            after: 90..99,
        };
        assert_eq!(
            hunk.text_edit(&rope, "a\n"),
            Err(FormatRefusal::EditOutsideDocument)
        );
    }

    #[test]
    fn test_touching_caret_at_a_line_start_drops_the_previous_lines_hunk() {
        // Hunks: line `a` (0..2) and line `d` (6..8). A caret at byte 2 starts
        // line `b`, which neither hunk covers.
        let hunks = hunks_between(BEFORE, "A\nb\nc\nD\n");
        assert!(touching(hunks.clone(), &(2..2)).is_empty());
        // A caret inside a changed line still keeps that line's hunk.
        assert_eq!(touching(hunks, &(6..6)).len(), 1);
    }

    #[test]
    fn test_touching_selection_ending_at_a_hunk_start_drops_that_hunk() {
        let hunks = hunks_between(BEFORE, "A\nb\nc\nD\n");
        let kept = touching(hunks, &(2..6));
        assert!(kept.is_empty(), "lines b and c hold no change: {kept:?}");
    }

    #[test]
    fn test_touching_keeps_an_insertion_at_the_selection_edge() {
        let insertion = Hunk {
            before: 4..4,
            after: 4..6,
        };
        assert_eq!(touching(vec![insertion], &(0..4)).len(), 1);
    }

    #[test]
    fn test_position_of_counts_utf16_units_after_a_wide_character() {
        let rope = Rope::from_str("é😀x\ny");
        // `é` is 2 bytes / 1 unit, `😀` is 4 bytes / 2 units: `x` sits at unit 3.
        let at_x = position_of(&rope, 6).expect("inside the rope");
        assert_eq!(at_x, Position::new(0, 3));
        let at_y = position_of(&rope, 8).expect("inside the rope");
        assert_eq!(at_y, Position::new(1, 0));
    }

    #[test]
    fn test_position_of_unicode_line_separator_is_no_line_break() {
        let rope = Rope::from_str("a\u{2028}b\nc");
        let at_b = position_of(&rope, 4).expect("inside the rope");
        assert_eq!(at_b, Position::new(0, 2));
        let at_c = position_of(&rope, 6).expect("inside the rope");
        assert_eq!(at_c, Position::new(1, 0));
    }

    #[test]
    fn test_position_of_past_the_end_is_refused() {
        let rope = Rope::from_str("ab");
        assert_eq!(
            position_of(&rope, 9),
            Err(FormatRefusal::EditOutsideDocument)
        );
    }
}
