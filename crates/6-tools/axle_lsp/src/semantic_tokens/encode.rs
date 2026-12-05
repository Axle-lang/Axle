//! Delta-compression of raw tokens into the LSP wire format.
//!
//! Each `RawToken` resolves to `(line, character, length, type, mods)`
//! through the `SourceMap`, then the stream is sorted, de-duplicated, and
//! turned into the 5-tuple delta encoding the protocol mandates (the first
//! tuple absolute, the rest relative to the previous token).

use tower_lsp::lsp_types::{Range, SemanticToken};

use super::collector::TokenCollector;

impl TokenCollector<'_> {
    /// Resolve each collected `RawToken` into `(line, character, length, type,
    /// mods)` via the SourceMap, then encode as delta-compressed LSP tokens.
    ///
    /// Positions and length go through [`axle_diagnostics::SourceMap::span_to_lsp_range`],
    /// the one UTF-16-aware conversion the diagnostics path already uses — so a
    /// multi-byte character before (or inside) a token shifts neither its
    /// column nor its length. The wire format counts UTF-16 code units, not
    /// bytes.
    pub(super) fn encode(
        &self,
        source_map: &axle_diagnostics::SourceMap,
        window: Option<Range>,
    ) -> Vec<SemanticToken> {
        let mut resolved: Vec<(u32, u32, u32, u32, u32)> = Vec::with_capacity(self.raw.len());
        for t in &self.raw {
            let range = match source_map.span_to_lsp_range(t.span) {
                Some(r) => r,
                None => continue,
            };
            // Require single-line tokens — LSP's delta format can't encode
            // multi-line tokens directly.
            if range.start.line != range.end.line {
                continue;
            }
            let line = range.start.line;
            // For a range request, keep only tokens on a line inside the
            // requested window (inclusive of both endpoints).
            if let Some(w) = window {
                if line < w.start.line || line > w.end.line {
                    continue;
                }
            }
            let character = range.start.character;
            let length = range.end.character.saturating_sub(range.start.character);
            if length == 0 {
                continue;
            }
            resolved.push((line, character, length, t.ty as u32, t.mods));
        }
        resolved.sort_by_key(|r| (r.0, r.1));
        // Drop duplicates produced by overlapping HIR nodes that share the
        // same source span (e.g. a method call that surfaces both `Method` and
        // the receiver under the same `callee_span` after sema-side rewrites).
        resolved.dedup_by_key(|r| (r.0, r.1, r.2));

        let mut out = Vec::with_capacity(resolved.len());
        let mut prev_line = 0u32;
        let mut prev_char = 0u32;
        for (line, character, length, ty, mods) in resolved {
            let delta_line = line - prev_line;
            let delta_start = if delta_line == 0 {
                character - prev_char
            } else {
                character
            };
            out.push(SemanticToken {
                delta_line,
                delta_start,
                length,
                token_type: ty,
                token_modifiers_bitset: mods,
            });
            prev_line = line;
            prev_char = character;
        }
        out
    }
}
