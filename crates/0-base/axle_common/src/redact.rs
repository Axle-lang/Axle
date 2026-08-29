//! Rewriting byte ranges out of a source text.
//!
//! Two consumers walk a text and a set of byte ranges and differ only in
//! what a range becomes: gone, or the same count of blanks. Written
//! twice, each copy's own comments named the other as its mirror — and
//! the property that matters to one of them, that blanking leaves every
//! following byte where it was, was asserted in neither.
//!
//! [`Redaction::Blanked`] is length-preserving **by construction**: every
//! byte of a redacted range becomes exactly one ASCII byte. A span
//! computed on the result therefore addresses the same character in the
//! input, which is what lets a diagnostic point into the file its author
//! wrote rather than into a rewrite of it.
//!
//! Ranges may arrive unsorted, overlapping, or past the end. They are
//! ordered, clamped to character boundaries and consumed once each, so a
//! stale span can neither slice mid-character nor panic.
//!
//! Entry/exit: pure over `&str`; no allocation beyond the returned
//! `String`.

/// What a redacted range becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redaction {
    /// The bytes are dropped. Every following byte moves left, so a span
    /// taken on the result does not address the input.
    Removed,
    /// Each byte becomes a space, except a newline, which stays one so
    /// the line numbering survives. The result has the input's length.
    Blanked,
}

/// The greatest character boundary at or below `at`, clamped to the
/// string's length.
fn floor_boundary(src: &str, at: usize) -> usize {
    let mut at = at.min(src.len());
    while at > 0 && !src.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// `src` with every range in `ranges` redacted per `how`.
pub fn redact(
    src: &str,
    ranges: impl IntoIterator<Item = (usize, usize)>,
    how: Redaction,
) -> String {
    let mut ranges: Vec<(usize, usize)> = ranges
        .into_iter()
        .map(|(s, e)| (floor_boundary(src, s), floor_boundary(src, e)))
        .filter(|(s, e)| e > s)
        .collect();
    if ranges.is_empty() {
        return src.to_string();
    }
    ranges.sort_unstable();

    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut pos = 0usize;
    for (start, end) in ranges {
        if start > pos {
            out.push_str(&src[pos..start]);
        }
        // A range nested in or overlapping the one before it opens below
        // `pos`; redacting from there would emit bytes already written.
        let from = start.max(pos);
        if how == Redaction::Blanked && end > from {
            for &b in &bytes[from..end] {
                out.push(if b == b'\n' { '\n' } else { ' ' });
            }
        }
        pos = end.max(pos);
    }
    if pos < src.len() {
        out.push_str(&src[pos..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_redact_removed_drops_the_range() {
        assert_eq!(redact("abcdef", [(2, 4)], Redaction::Removed), "abef");
    }

    #[test]
    fn test_redact_blanked_keeps_every_following_byte_in_place() {
        let src = "use crate::a;\nfn f() {}\n";
        let out = redact(src, [(0, 13)], Redaction::Blanked);
        assert_eq!(out.len(), src.len(), "the whole point of blanking");
        assert_eq!(&out[13..], &src[13..], "the tail did not move");
        assert!(out[..13].chars().all(|c| c == ' '));
    }

    #[test]
    fn test_redact_blanked_keeps_newlines_so_lines_still_count() {
        let out = redact("a\nb\nc", [(0, 5)], Redaction::Blanked);
        assert_eq!(out, " \n \n ");
    }

    #[test]
    fn test_redact_takes_ranges_unsorted() {
        let a = redact("abcdefgh", [(6, 8), (0, 2)], Redaction::Removed);
        let b = redact("abcdefgh", [(0, 2), (6, 8)], Redaction::Removed);
        assert_eq!(a, "cdef");
        assert_eq!(a, b);
    }

    #[test]
    fn test_redact_overlapping_ranges_emit_each_byte_once() {
        assert_eq!(
            redact("abcdefgh", [(1, 5), (3, 7)], Redaction::Removed),
            "ah"
        );
        let src = "abcdefgh";
        let out = redact(src, [(1, 5), (3, 7)], Redaction::Blanked);
        assert_eq!(out.len(), src.len());
        assert_eq!(out, "a      h");
    }

    /// A range fully inside one already consumed must not re-emit, and
    /// must not walk `pos` backwards.
    #[test]
    fn test_redact_nested_range_neither_duplicates_nor_rewinds() {
        let src = "abcdefgh";
        let out = redact(src, [(1, 7), (3, 5)], Redaction::Blanked);
        assert_eq!(out.len(), src.len());
        assert_eq!(out, "a      h");
    }

    #[test]
    fn test_redact_range_past_the_end_is_clamped() {
        let src = "abc";
        assert_eq!(redact(src, [(1, 99)], Redaction::Removed), "a");
        assert_eq!(redact(src, [(1, 99)], Redaction::Blanked).len(), src.len());
    }

    /// A boundary landing inside a character snaps down, so the range
    /// takes the whole character rather than half of it — and blanking
    /// still returns the input's length.
    #[test]
    fn test_redact_mid_character_boundary_snaps_to_the_whole_character() {
        let src = "aé b";
        assert!(!src.is_char_boundary(2), "the fixture straddles `é`");
        let out = redact(src, [(2, 3)], Redaction::Blanked);
        assert_eq!(out.len(), src.len());
        assert_eq!(out, "a   b");
        assert_eq!(redact(src, [(2, 3)], Redaction::Removed), "a b");
    }

    #[test]
    fn test_redact_no_ranges_returns_the_input() {
        let empty: [(usize, usize); 0] = [];
        assert_eq!(redact("abc", empty, Redaction::Blanked), "abc");
        assert_eq!(redact("abc", [(2, 2)], Redaction::Removed), "abc");
    }
}
