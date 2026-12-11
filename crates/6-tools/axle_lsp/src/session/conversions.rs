//! Conversions between LSP wire types and Axle's internal spans.
//!
//! The forward direction (Axle `Span` → `lsp_types::Range`) lives in
//! [`axle_diagnostics::SourceMap::span_to_lsp_range`]. Here we handle the
//! reverse: an LSP `Position` back to a byte offset inside the
//! rope-backed document, which is what
//! [`axle_hir::query::span_index::SpanIndex::smallest_enclosing`] expects.
//!
//! `Position::character` is a UTF-16 code-unit column (the LSP 3.17
//! default encoding); it is converted to a UTF-8 byte column through
//! [`axle_diagnostics::source::column_utf16_to_bytes`], the symmetric
//! inverse of the forward direction's `character` encoding.

use std::iter::{Enumerate, Peekable};
use std::ops::Range as ByteRange;

use ropey::iter::Bytes;
use ropey::Rope;
use tower_lsp::lsp_types::{Position, Range, Url};

use axle_diagnostics::source::{column_utf16_to_bytes, LspRange as AxleLspRange};
use axle_diagnostics::{SourceId, SourceMap};

/// The lines of a rope as the editor counts them: ended by `\n`, `\r\n` or a
/// lone `\r`, and nothing else.
///
/// The rope's own line methods also break at U+000B, U+000C, U+0085, U+2028 and
/// U+2029, which the protocol does not, so any line number crossing the wire
/// goes through here instead. Each item is the byte range of one line,
/// terminator included; a text ending in a terminator ends with an empty line,
/// as an editor shows it.
pub struct LspLines<'rope> {
    bytes: Peekable<Enumerate<Bytes<'rope>>>,
    start: usize,
    len: usize,
    finished: bool,
}

impl<'rope> LspLines<'rope> {
    /// The lines of `rope`, first to last.
    pub fn of(rope: &'rope Rope) -> Self {
        Self {
            bytes: rope.bytes().enumerate().peekable(),
            start: 0,
            len: rope.len_bytes(),
            finished: false,
        }
    }

    /// The byte range of line `line`, `None` past the last line.
    pub fn range_of(rope: &'rope Rope, line: usize) -> Option<ByteRange<usize>> {
        Self::of(rope).nth(line)
    }

    /// The line holding byte offset `byte` and its number; an offset on a
    /// terminator belongs to the line that terminator ends, and the offset at
    /// the very end of the text to the last line. `None` past the end.
    pub fn containing(rope: &'rope Rope, byte: usize) -> Option<(usize, ByteRange<usize>)> {
        let mut last = None;
        for (number, line) in Self::of(rope).enumerate() {
            if byte < line.end {
                return Some((number, line));
            }
            last = Some((number, line));
        }
        last.filter(|(_, line)| byte == line.end)
    }
}

impl Iterator for LspLines<'_> {
    type Item = ByteRange<usize>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        while let Some((index, byte)) = self.bytes.next() {
            let ends_line = match byte {
                b'\n' => true,
                // A `\r` that opens a `\r\n` pair is ended by its `\n`.
                b'\r' => !matches!(self.bytes.peek(), Some((_, b'\n'))),
                _ => false,
            };
            if ends_line {
                let line = self.start..index + 1;
                self.start = index + 1;
                return Some(line);
            }
        }
        self.finished = true;
        Some(self.start..self.len)
    }
}

/// Every line of `rope` as text, terminator included.
pub fn lsp_line_texts(rope: &Rope) -> impl Iterator<Item = String> + '_ {
    LspLines::of(rope).filter_map(|line| rope.get_byte_slice(line).map(|text| text.to_string()))
}

/// Convert an LSP position to a byte offset inside the rope.
/// Returns `None` if the position lies past the rope's last line.
/// `pos.character` is interpreted as a UTF-16 code-unit column.
///
/// A column past the line's end clamps to the end of the line's *text*, as
/// LSP 3.17 asks: the terminator is cut before the conversion, or the clamp
/// would land on the first byte of the next line.
pub fn position_to_offset(rope: &Rope, pos: Position) -> Option<u32> {
    let line = LspLines::range_of(rope, pos.line as usize)?;
    let line_start = line.start;
    let line_with_terminator = rope.get_byte_slice(line)?.to_string();
    let line_text = line_with_terminator.trim_end_matches(['\n', '\r']);
    let col_bytes = column_utf16_to_bytes(line_text, pos.character) as usize;
    let raw = line_start.checked_add(col_bytes)?;
    u32::try_from(raw).ok()
}

/// The editor URI for a span's source file, looked up in the
/// (multi-file) source map. Returns `None` for the anonymous source id or
/// a path that isn't an absolute file path. Lets navigation resolve a
/// target that lives in a different project file.
pub fn uri_for_source(source_map: &SourceMap, source: SourceId) -> Option<Url> {
    let file = source_map.file(source)?;
    Url::from_file_path(&file.path).ok()
}

/// Adapt `axle_diagnostics::LspRange` to `tower_lsp::lsp_types::Range`.
/// Both are zero-based and half-open — purely a name conversion.
pub fn to_tower_range(r: AxleLspRange) -> Range {
    Range {
        start: Position::new(r.start.line, r.start.character),
        end: Position::new(r.end.line, r.end.character),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_position_to_offset_column_past_line_end_clamps_to_same_line() {
        let rope = Rope::from_str("abc\nxyz");
        let past_end = Position::new(0, 99);
        assert_eq!(position_to_offset(&rope, past_end), Some(3));
    }

    #[test]
    fn test_position_to_offset_crlf_line_clamps_before_terminator() {
        let rope = Rope::from_str("abc\r\nxyz");
        let past_end = Position::new(0, 99);
        assert_eq!(position_to_offset(&rope, past_end), Some(3));
    }

    #[test]
    fn test_position_to_offset_line_past_last_is_none() {
        let rope = Rope::from_str("abc");
        assert_eq!(position_to_offset(&rope, Position::new(5, 0)), None);
    }

    /// U+2028 is three bytes in UTF-8 and one line break to the rope, none to
    /// the protocol.
    const LINE_SEPARATOR: &str = "\u{2028}";

    #[test]
    fn test_position_to_offset_unicode_line_separator_is_no_line_break() {
        let text = format!("a{LINE_SEPARATOR}b\nxyz");
        let rope = Rope::from_str(&text);
        let second_line = Position::new(1, 1);
        let expected = text
            .find('x')
            .map(|at| at + 1)
            .and_then(|at| u32::try_from(at).ok());
        assert_eq!(position_to_offset(&rope, second_line), expected);
    }

    #[test]
    fn test_lsp_lines_count_only_protocol_terminators() {
        let text = format!("a{LINE_SEPARATOR}b\r\nc\rd\n");
        let rope = Rope::from_str(&text);
        let lines: Vec<String> = lsp_line_texts(&rope).collect();
        assert_eq!(
            lines,
            vec![
                format!("a{LINE_SEPARATOR}b\r\n"),
                "c\r".to_string(),
                "d\n".to_string(),
                String::new()
            ]
        );
    }

    #[test]
    fn test_lsp_lines_containing_a_byte_inside_a_crlf_is_the_line_it_ends() {
        let rope = Rope::from_str("ab\r\ncd");
        assert_eq!(LspLines::containing(&rope, 3), Some((0, 0..4)));
        assert_eq!(LspLines::containing(&rope, 4), Some((1, 4..6)));
        assert_eq!(LspLines::containing(&rope, 6), Some((1, 4..6)));
        assert_eq!(LspLines::containing(&rope, 7), None);
    }
}
