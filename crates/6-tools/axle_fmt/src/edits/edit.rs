//! Minimal edits — the smallest line replacements that turn one text into
//! another.
//!
//! A client that replaces a whole buffer loses its cursor, selections and undo
//! granularity on every format. The per-line script of [`crate::edits::diff`] already
//! says which lines moved; this module folds it into contiguous replacements
//! over the original's line numbers, which a language-server maps to its
//! text-edit type.
//!
//! Entry: the text as it is and as the formatter would write it. Exit: edits
//! over `before`'s lines, in order and non-overlapping; applying them to
//! `before` yields `after` exactly.

use crate::edits::diff::{line_diff, DiffLineKind};

/// Replace the `line_count` lines of the original starting at `first_line`
/// (0-based) by `replacement`, which carries its own line terminators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineEdit {
    /// First replaced line of the original, 0-based.
    pub first_line: usize,
    /// How many original lines are replaced; `0` is a pure insertion.
    pub line_count: usize,
    /// The text that takes their place.
    pub replacement: String,
}

/// The edits that turn `before` into `after`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditScript {
    /// Edits in original order.
    pub edits: Vec<LineEdit>,
}

impl EditScript {
    /// Whether the two texts were already equal.
    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    /// Apply the script to `before` — the inverse check of
    /// [`EditScript::between`].
    pub fn apply(&self, before: &str) -> String {
        let lines: Vec<&str> = before.split_inclusive('\n').collect();
        let mut out = String::with_capacity(before.len());
        let mut cursor = 0usize;
        for edit in &self.edits {
            for line in lines.get(cursor..edit.first_line).unwrap_or_default() {
                out.push_str(line);
            }
            out.push_str(&edit.replacement);
            cursor = edit.first_line.saturating_add(edit.line_count);
        }
        for line in lines.get(cursor..).unwrap_or_default() {
            out.push_str(line);
        }
        out
    }

    /// The minimal contiguous line replacements from `before` to `after`.
    ///
    /// Lines are compared with their terminators (see [`line_diff`]), and the
    /// replacement text keeps `after`'s terminators, so a file that only
    /// changes its line endings is an edit, not an empty script.
    pub fn between(before: &str, after: &str) -> EditScript {
        let script = line_diff(before, after);
        let after_lines: Vec<&str> = after.split_inclusive('\n').collect();

        let mut edits: Vec<LineEdit> = Vec::new();
        let mut open: Option<LineEdit> = None;
        let mut before_line = 0usize;
        let mut after_line = 0usize;
        for entry in &script {
            match entry.kind {
                DiffLineKind::Keep => {
                    edits.extend(open.take());
                    before_line += 1;
                    after_line += 1;
                }
                DiffLineKind::Removed => {
                    let edit = open.get_or_insert(LineEdit {
                        first_line: before_line,
                        line_count: 0,
                        replacement: String::new(),
                    });
                    edit.line_count += 1;
                    before_line += 1;
                }
                DiffLineKind::Added => {
                    let edit = open.get_or_insert(LineEdit {
                        first_line: before_line,
                        line_count: 0,
                        replacement: String::new(),
                    });
                    edit.replacement
                        .push_str(after_lines.get(after_line).copied().unwrap_or_default());
                    after_line += 1;
                }
            }
        }
        edits.extend(open);
        EditScript { edits }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trips(before: &str, after: &str) -> EditScript {
        let script = EditScript::between(before, after);
        assert_eq!(script.apply(before), after);
        script
    }

    #[test]
    fn test_minimal_edits_equal_texts_need_no_edit() {
        assert!(round_trips("a\nb\n", "a\nb\n").is_empty());
    }

    #[test]
    fn test_minimal_edits_touch_only_the_changed_line() {
        let script = round_trips("a\nb\nc\n", "a\nB\nc\n");
        assert_eq!(
            script.edits,
            vec![LineEdit {
                first_line: 1,
                line_count: 1,
                replacement: "B\n".to_string()
            }]
        );
    }

    #[test]
    fn test_minimal_edits_insertion_and_deletion() {
        let inserted = round_trips("a\nc\n", "a\nb\nc\n");
        assert_eq!(inserted.edits.len(), 1);
        assert_eq!(inserted.edits[0].line_count, 0);
        let deleted = round_trips("a\nb\nc\n", "a\nc\n");
        assert_eq!(deleted.edits[0].replacement, "");
        assert_eq!(deleted.edits[0].line_count, 1);
    }

    #[test]
    fn test_minimal_edits_line_ending_change_is_an_edit() {
        let script = round_trips("a\r\nb\r\n", "a\nb\n");
        assert!(!script.is_empty());
    }

    #[test]
    fn test_minimal_edits_missing_final_newline_round_trips() {
        round_trips("a\nb", "a\nb\n");
        round_trips("", "a\n");
        round_trips("a\n", "");
    }
}
