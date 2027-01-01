//! Painted pieces into the wire format.
//!
//! The protocol places a token by line and by UTF-16 column, relative to the token
//! before it. The pieces come in the order they start and never overlap, so one walk
//! over the text places them all: the cost is the length of the file, however many
//! tokens it has. A piece over several lines is cut at each of them, which the wire
//! format cannot say otherwise.

use tower_lsp::lsp_types::{Range, SemanticToken};

use super::role::{Painted, Role};

/// The tokens of `pieces` over `text`, limited to the lines of `window`.
pub(super) fn encode(text: &str, pieces: &[Painted], window: Option<Range>) -> Vec<SemanticToken> {
    let mut writer = Writer {
        walk: Walk {
            text,
            offset: 0,
            line: 0,
            column: 0,
        },
        window,
        tokens: Vec::with_capacity(pieces.len()),
        last_line: 0,
        last_column: 0,
    };
    for piece in pieces {
        writer.write(piece);
    }
    writer.tokens
}

/// A place in the text, which only moves forward.
struct Walk<'t> {
    text: &'t str,
    offset: usize,
    line: u32,
    /// In UTF-16 code units.
    column: u32,
}

impl Walk<'_> {
    /// Cross one character. A line ends with `\n`, `\r\n` or a lone `\r`.
    fn step(&mut self) -> Option<Crossed> {
        let rest = self.text.get(self.offset..)?;
        let mut characters = rest.chars();
        let character = characters.next()?;
        self.offset += character.len_utf8();
        let ends_line = match character {
            '\n' => true,
            '\r' => characters.next() != Some('\n'),
            _ => false,
        };
        if ends_line {
            self.line += 1;
            self.column = 0;
            return Some(Crossed::LineEnd);
        }
        self.column += character.len_utf16() as u32;
        // The `\r` of a `\r\n` belongs to the end of the line, not to its text.
        Some(match character {
            '\r' => Crossed::LineEnd,
            _ => Crossed::Text,
        })
    }

    fn advance_to(&mut self, offset: usize) {
        while self.offset < offset && self.step().is_some() {}
    }
}

/// What one step of a [`Walk`] went over.
#[derive(PartialEq, Eq)]
enum Crossed {
    Text,
    LineEnd,
}

struct Writer<'t> {
    walk: Walk<'t>,
    window: Option<Range>,
    tokens: Vec<SemanticToken>,
    last_line: u32,
    last_column: u32,
}

impl Writer<'_> {
    fn write(&mut self, piece: &Painted) {
        self.walk.advance_to(piece.start as usize);
        let end = piece.end as usize;
        while self.walk.offset < end {
            let (line, column) = (self.walk.line, self.walk.column);
            let mut text_end = column;
            while self.walk.offset < end && self.walk.step() == Some(Crossed::Text) {
                text_end = self.walk.column;
            }
            self.push(line, column, text_end - column, piece.role);
            if self.walk.offset >= self.walk.text.len() {
                return;
            }
        }
    }

    fn push(&mut self, line: u32, column: u32, length: u32, role: Role) {
        let is_wanted = self
            .window
            .is_none_or(|w| (w.start.line..=w.end.line).contains(&line));
        if length == 0 || !is_wanted {
            return;
        }
        let delta_line = line - self.last_line;
        let delta_start = match delta_line {
            0 => column - self.last_column,
            _ => column,
        };
        self.tokens.push(SemanticToken {
            delta_line,
            delta_start,
            length,
            token_type: role.kind as u32,
            token_modifiers_bitset: role.modifiers,
        });
        self.last_line = line;
        self.last_column = column;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_tokens::legend::Tok;

    fn piece(start: u32, end: u32) -> Painted {
        let role = Role::of(Tok::String);
        Painted { start, end, role }
    }

    /// `(line delta, column delta, length)` of each token.
    fn placed(text: &str, pieces: &[Painted]) -> Vec<(u32, u32, u32)> {
        let tokens = encode(text, pieces, None);
        let place = |t: &SemanticToken| (t.delta_line, t.delta_start, t.length);
        tokens.iter().map(place).collect()
    }

    #[test]
    fn test_encode_counts_utf16_units() {
        let text = "é😀 ab";
        let start = text.find("ab").expect("the word") as u32;
        assert_eq!(placed(text, &[piece(start, start + 2)]), [(0, 4, 2)]);
    }

    #[test]
    fn test_encode_cuts_a_piece_at_each_kind_of_line_end() {
        let text = "ab\ncd\r\n\nef\rgh";
        let whole = piece(0, text.len() as u32);
        assert_eq!(
            placed(text, &[whole]),
            [(0, 0, 2), (1, 0, 2), (2, 0, 2), (1, 0, 2)]
        );
    }

    #[test]
    fn test_encode_a_piece_past_the_end_of_the_text_stops_there() {
        assert_eq!(placed("ab", &[piece(1, 9)]), [(0, 1, 1)]);
        assert!(placed("ab", &[piece(7, 9)]).is_empty());
    }
}
