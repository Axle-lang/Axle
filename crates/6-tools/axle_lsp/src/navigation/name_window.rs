//! Bounded re-lex of a source window — the one text-recovery primitive the
//! navigation handlers share while declaration names carry no span of their own.
//!
//! A window is cut by byte offsets that come from heuristics, so its ends can
//! land inside a multi-byte character; each end is moved to the nearest
//! character boundary instead of dropping the whole window. The window is lexed
//! with the recovering lexer, so a literal the cut leaves unterminated costs only
//! its own tokens, never the identifiers before it.
//!
//! Entry: a [`UnitView`], a source id and a byte range. Exit: the window's tokens
//! with spans addressing the whole file (never the window).

use axle_diagnostics::{SourceId, Span};
use axle_lexer::{tokenize_recovering, SpannedToken};

use super::unit_view::UnitView;

impl UnitView<'_> {
    /// The tokens lexed from `[start, end)` of `source`, with file-absolute spans.
    ///
    /// Empty when the file is unknown to the source map or the window starts
    /// past its end; a window reaching past the end is clipped to it.
    pub(crate) fn tokens_in(
        &self,
        source: SourceId,
        start: usize,
        end: usize,
    ) -> Vec<SpannedToken> {
        let Some(file) = self.source_map.file(source) else {
            return Vec::new();
        };
        let text: &str = &file.text;
        let from = ceil_char_boundary(text, start);
        let to = floor_char_boundary(text, end);
        let Some(window) = text.get(from..to) else {
            return Vec::new();
        };
        let Ok(base) = u32::try_from(from) else {
            return Vec::new();
        };
        let (tokens, _lex_errors) = tokenize_recovering(window, source);
        tokens
            .into_iter()
            .map(|token| SpannedToken {
                span: Span::with_source(
                    source,
                    base.saturating_add(token.span.start()),
                    base.saturating_add(token.span.end()),
                ),
                token: token.token,
            })
            .collect()
    }
}

/// The largest character boundary at or below `index`, clipped to the text.
fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut at = index.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The smallest character boundary at or above `index`, clipped to the text.
fn ceil_char_boundary(text: &str, index: usize) -> usize {
    let mut at = index.min(text.len());
    while !text.is_char_boundary(at) {
        at += 1;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_boundaries_move_off_the_middle_of_a_multibyte_character() {
        let text = "aéb";
        assert_eq!(floor_char_boundary(text, 2), 1);
        assert_eq!(ceil_char_boundary(text, 2), 3);
        assert_eq!(floor_char_boundary(text, 99), text.len());
        assert_eq!(ceil_char_boundary(text, 99), text.len());
    }
}
