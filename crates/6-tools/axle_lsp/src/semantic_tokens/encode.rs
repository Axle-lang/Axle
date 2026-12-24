//! Delta-compression of raw tokens into the LSP wire format.
//!
//! Each `RawToken` is placed on its line through the `SourceMap`, then the
//! stream is sorted, de-duplicated, and turned into the delta encoding the protocol mandates (the first
//! token absolute, the rest relative to the previous token).

use tower_lsp::lsp_types::{Position, Range, SemanticToken};

use axle_diagnostics::SourceMap;

use super::collector::{RawToken, TokenCollector};

/// A token where the editor will draw it. Columns and lengths count UTF-16 code
/// units, as the wire format does.
struct PlacedToken {
    line: u32,
    character: u32,
    length: u32,
    kind: u32,
    modifiers: u32,
}

impl PlacedToken {
    /// `None` for a token with no place in the text, an empty one, or one that
    /// spans several lines, which the wire format cannot say.
    fn of(raw: &RawToken, source_map: &SourceMap) -> Option<Self> {
        let range = source_map.span_to_lsp_range(raw.span)?;
        let on_one_line = range.start.line == range.end.line;
        let length = range.end.character.saturating_sub(range.start.character);
        if !on_one_line || length == 0 {
            return None;
        }
        Some(Self {
            line: range.start.line,
            character: range.start.character,
            length,
            kind: raw.ty as u32,
            modifiers: raw.mods,
        })
    }

    /// This token as an offset from `previous`, the start of the token before it.
    fn relative_to(&self, previous: Position) -> SemanticToken {
        let delta_line = self.line - previous.line;
        let delta_start = match delta_line {
            0 => self.character - previous.character,
            _ => self.character,
        };
        SemanticToken {
            delta_line,
            delta_start,
            length: self.length,
            token_type: self.kind,
            token_modifiers_bitset: self.modifiers,
        }
    }
}

impl TokenCollector<'_> {
    /// The collected tokens in wire form, limited to the lines of `window` when
    /// the client asked for a range.
    pub(super) fn encode(
        &self,
        source_map: &SourceMap,
        window: Option<Range>,
    ) -> Vec<SemanticToken> {
        let is_wanted = |token: &PlacedToken| {
            window.is_none_or(|w| (w.start.line..=w.end.line).contains(&token.line))
        };
        let mut tokens: Vec<PlacedToken> = self
            .raw
            .iter()
            .filter_map(|raw| PlacedToken::of(raw, source_map))
            .filter(is_wanted)
            .collect();
        // The sort is stable, so of two tokens on one place the first collected
        // wins: what sema decided is collected before any lexical guess.
        tokens.sort_by_key(|token| (token.line, token.character));
        tokens.dedup_by_key(|token| (token.line, token.character, token.length));

        let mut previous = Position::new(0, 0);
        let mut encoded = Vec::with_capacity(tokens.len());
        for token in tokens {
            encoded.push(token.relative_to(previous));
            previous = Position::new(token.line, token.character);
        }
        encoded
    }
}
