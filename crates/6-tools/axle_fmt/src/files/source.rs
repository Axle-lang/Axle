//! Source offsets — where a line begins and ends, and how much blank space
//! precedes one.
//!
//! The formatter keeps no line index: the AST carries byte spans into the
//! original text, and every question about the author's layout is asked of
//! those bytes. Three such questions exist — where the line holding an offset
//! starts (comment directives), where the line after one ends (a run's trailing
//! comment), and how many blank lines sit before one (the sequencer's spacing)
//! — and they live here so a fourth cannot be written three modules over.
//!
//! Entry: the source text and a byte offset inside it. Exit: another byte
//! offset, or a count; every function is total over the text and never
//! panics. The two line questions answer `None` for an offset that is not on a
//! character boundary of the text (or past it) and for a result that does not
//! fit a `u32`, so a wrong offset is a refusal the caller handles rather than
//! a plausible-looking `0`.

/// First byte of the line `pos` sits on, or `0` on the first line. `None` when
/// `pos` is past the text or inside a multi-byte character.
pub(crate) fn line_start(src: &str, pos: u32) -> Option<u32> {
    let head = src.get(..pos as usize)?;
    match head.rfind('\n') {
        Some(i) => u32::try_from(i).ok()?.checked_add(1),
        None => Some(0),
    }
}

/// First byte past the newline that ends the line `pos` sits on — or the end of
/// the text when that line is the last one. `None` when `pos` is past the text
/// or inside a multi-byte character, or when the answer does not fit a `u32`.
pub(crate) fn line_end_after(src: &str, pos: u32) -> Option<u32> {
    let tail = src.get(pos as usize..)?;
    let end = match tail.find('\n') {
        Some(i) => (pos as usize).checked_add(i)?.checked_add(1)?,
        None => src.len(),
    };
    u32::try_from(end).ok()
}

/// Count the blank lines immediately preceding byte offset `pos`, capped at
/// `max`.
///
/// Walks back over the trailing run of whitespace and newlines from the last
/// non-blank byte: `n` newlines in that run means `n - 1` blank lines.
/// Anchoring on `pos` alone keeps the count correct across a compound statement
/// whose AST span under-covers its trailing block.
pub(crate) fn blank_lines_before(src: &str, pos: u32, max: usize) -> usize {
    let bytes = src.as_bytes();
    let mut i = (pos as usize).min(bytes.len());
    let mut newlines = 0usize;
    while i > 0 {
        i -= 1;
        match bytes[i] {
            b'\n' => newlines += 1,
            b' ' | b'\t' | b'\r' => {}
            _ => break,
        }
    }
    newlines.saturating_sub(1).min(max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_line_start_is_the_byte_after_the_previous_newline() {
        let src = "a\n  b\n";
        assert_eq!(line_start(src, 4), Some(2));
        assert_eq!(line_start(src, 0), Some(0));
    }

    #[test]
    fn test_line_start_refuses_an_offset_inside_a_character_or_past_the_end() {
        let src = "é\nb";
        assert_eq!(line_start(src, 1), None);
        assert_eq!(line_start(src, 99), None);
        assert_eq!(line_start(src, 3), Some(3));
    }

    #[test]
    fn test_line_end_after_passes_the_newline_or_clamps_to_the_end() {
        let src = "ab\ncd";
        assert_eq!(line_end_after(src, 0), Some(3));
        assert_eq!(line_end_after(src, 3), Some(src.len() as u32));
    }

    #[test]
    fn test_line_end_after_refuses_an_offset_inside_a_character_or_past_the_end() {
        let src = "é\nb";
        assert_eq!(line_end_after(src, 1), None);
        assert_eq!(line_end_after(src, 99), None);
    }

    #[test]
    fn test_blank_lines_before_counts_and_caps() {
        let src = "a\n\n\n\nb";
        assert_eq!(blank_lines_before(src, 5, 1), 1);
        assert_eq!(blank_lines_before(src, 5, 9), 3);
    }
}
