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
//! offset, or a count; every function is total over the text, clamping rather
//! than panicking on an offset at or past its end.

/// First byte of the line `pos` sits on, or `0` at the start of the text.
pub(crate) fn line_start(src: &str, pos: u32) -> u32 {
    src.get(..pos as usize)
        .and_then(|head| head.rfind('\n').map(|i| i as u32 + 1))
        .unwrap_or(0)
}

/// First byte past the newline that ends the line `pos` sits on — or the end of
/// the text when that line is the last one.
pub(crate) fn line_end_after(src: &str, pos: u32) -> u32 {
    match src.get(pos as usize..).and_then(|tail| tail.find('\n')) {
        Some(i) => pos + i as u32 + 1,
        None => src.len() as u32,
    }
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
        assert_eq!(line_start(src, 4), 2);
        assert_eq!(line_start(src, 0), 0);
    }

    #[test]
    fn test_line_end_after_passes_the_newline_or_clamps_to_the_end() {
        let src = "ab\ncd";
        assert_eq!(line_end_after(src, 0), 3);
        assert_eq!(line_end_after(src, 3), src.len() as u32);
    }

    #[test]
    fn test_blank_lines_before_counts_and_caps() {
        let src = "a\n\n\n\nb";
        assert_eq!(blank_lines_before(src, 5, 1), 1);
        assert_eq!(blank_lines_before(src, 5, 9), 3);
    }
}
