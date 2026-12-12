//! Source-anchoring helpers for [`super`]'s inlay-hint collector.
//!
//! Pure functions over the document rope: they turn a HIR span into the
//! byte offset a hint attaches to (the `=` of a `let`, the name-end of a
//! lambda parameter) and read a lambda head's `(…)` region out of the
//! source. No LSP state — the collector owns the walk; this module owns the
//! byte arithmetic.

use ropey::Rope;
use tower_lsp::lsp_types::{InlayHint, InlayHintKind, InlayHintLabel, Position};

use axle_diagnostics::{SourceId, SourceMap, Span};
use axle_hir::stmt::HirVariableDecl;
use axle_lexer::{brackets, tokenize_recovering, Token};

use super::Collector;
use crate::hover::render::render_type;
use crate::session::conversions::to_tower_range;

/// The editor position of byte offset `byte` of `source`, or `None` when the
/// source map cannot place it (an anonymous source, an offset past the text).
pub(super) fn position_at(source_map: &SourceMap, source: SourceId, byte: u32) -> Option<Position> {
    let anchor = Span::with_source(source, byte, byte);
    let start = to_tower_range(source_map.span_to_lsp_range(anchor)?).start;
    Some(Position {
        line: start.line,
        character: start.character,
    })
}

impl Collector<'_> {
    /// A `: T` type hint on an inferred `let` / `const` declaration, anchored
    /// just before the assignment `=`. `None` when the declaration has no
    /// initializer, already spells its type, or the anchor can't be mapped to
    /// an LSP position.
    pub(super) fn declaration_hint(
        &self,
        stmt_span: Span,
        decl: &HirVariableDecl,
    ) -> Option<InlayHint> {
        // Anchor the hint just before the assignment `=`, bounding the search to the
        // declaration's left-hand side (statement start to initializer start), so a
        // `=` inside an RHS string literal past `lhs_end` is never mistaken for it.
        // Without an initializer there is no `=`, hence no hint.
        let lhs_end = decl.init.as_ref().map(|e| e.span.start())?;
        let head = rope_slice(self.rope, stmt_span.start(), lhs_end)?;
        let eq_off = head.find('=')?;
        // Skip a declaration that already carries an explicit type: in the
        // `let`/`const` grammar the only `:` before `=` is the annotation
        // separator, and inferred declarations have none — only those get a hint,
        // else the label would echo the type already on screen.
        if head.get(..eq_off).is_some_and(|h| h.contains(':')) {
            return None;
        }
        // A zero-width span at the `=` byte; the hint renders just before it.
        // Drop the hint (rather than mis-anchor at column 0) if the offset
        // can't be represented — unreachable for a real LHS, but cheap.
        let anchor_byte = stmt_span.start() + u32::try_from(eq_off).ok()?;
        let position = position_at(self.source_map, stmt_span.source(), anchor_byte)?;
        let ty_str = render_type(self.hir, &decl.ty);

        Some(InlayHint {
            position,
            label: InlayHintLabel::String(format!(": {} ", ty_str)),
            kind: Some(InlayHintKind::TYPE),
            text_edits: None,
            tooltip: None,
            padding_left: None,
            padding_right: None,
            data: None,
        })
    }
}

/// A lambda head longer than this isn't a real parameter list — bail out
/// rather than scan the rest of a large buffer when a recovered HIR's
/// parens don't balance.
const MAX_LAMBDA_HEAD_BYTES: usize = 4096;

/// `true` when the first non-whitespace byte at `start` is `(` — the shape
/// of a lambda head `(params) => …`, as opposed to the identifier a bare
/// named-function value (`let g = foo;`) begins with. Guards the hoisted-
/// lambda hint path against scanning a named reference's later `(`.
pub(super) fn starts_with_paren(rope: &Rope, start: u32) -> bool {
    let s = start as usize;
    if s >= rope.len_bytes() {
        return false;
    }
    rope.byte_slice(s..).chars().find(|c| !c.is_whitespace()) == Some('(')
}

/// The source text *between* a lambda's head `(` and its matching `)`,
/// plus the absolute byte offset of the first character past the `(`.
/// `span_start` is the byte offset the lambda begins at (the `(` token
/// itself for a bare lambda, or the enclosing `FnValue` / `Closure`
/// expression's start after hoisting); the text is lexed forward from it and
/// the head's `(` paired with its closer by the lexer's own bracket matcher,
/// so a `(`/`)` nested in the head or hidden in a literal can't close the
/// list early. `None` for a lambda with no parenthesised head, or an
/// unbalanced one within the scan bound.
pub(super) fn lambda_param_region(rope: &Rope, span_start: u32) -> Option<(String, u32)> {
    let start = span_start as usize;
    if start >= rope.len_bytes() {
        return None;
    }
    let window = head_window(rope, start);
    let (tokens, _lex_errors) = tokenize_recovering(&window, SourceId::ANONYMOUS);
    let open = tokens
        .iter()
        .position(|spanned| spanned.token == Token::LParen)?;
    let close = brackets::matching_close(&tokens, open).ok()?;
    let region_from = tokens.get(open)?.span.end() as usize;
    let region_to = tokens.get(close)?.span.start() as usize;
    let region = window.get(region_from..region_to)?.to_string();
    let region_start = u32::try_from(start.checked_add(region_from)?).ok()?;
    Some((region, region_start))
}

/// The text from byte `start` on, cut once it outgrows
/// [`MAX_LAMBDA_HEAD_BYTES`] so a lambda whose parens never balance does not
/// drag the rest of a large buffer through the lexer.
fn head_window(rope: &Rope, start: usize) -> String {
    let mut window = String::new();
    for c in rope.byte_slice(start..).chars() {
        if window.len() > MAX_LAMBDA_HEAD_BYTES {
            break;
        }
        window.push(c);
    }
    window
}

/// Absolute byte offset just past the parameter name in one comma-split
/// segment of a lambda head (`seg_start` is the segment's byte offset
/// within the region, `region_start` the region's absolute byte offset).
/// `None` for a segment with no leading identifier (an empty or malformed
/// slot).
pub(super) fn name_end_anchor(segment: &str, seg_start: usize, region_start: u32) -> Option<u32> {
    let leading = segment.len() - segment.trim_start().len();
    let rest = segment.get(leading..)?;
    let name_len = rest
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '_'))
        .map_or(rest.len(), |(i, _)| i);
    if name_len == 0 {
        return None;
    }
    let end_in_region = seg_start + leading + name_len;
    region_start.checked_add(u32::try_from(end_in_region).ok()?)
}

/// The document slice `[start, end)` as an owned `String`, or `None` when
/// `end` runs past the buffer.
fn rope_slice(rope: &Rope, start: u32, end: u32) -> Option<String> {
    let s = start as usize;
    let e = end as usize;
    if e > rope.len_bytes() {
        return None;
    }
    Some(rope.byte_slice(s..e).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAMBDA_SOURCE: &str = "let f = (x, y) => x + y;";

    /// A byte offset beyond every fixture text here.
    const PAST_THE_END: u32 = 9_999;

    fn lambda_start() -> u32 {
        u32::try_from("let f = ".len()).expect("fixture offset fits")
    }

    #[test]
    fn test_lambda_param_region_returns_the_head_text_and_its_offset() {
        let rope = Rope::from_str(LAMBDA_SOURCE);
        let (region, region_start) =
            lambda_param_region(&rope, lambda_start()).expect("a balanced head");
        assert_eq!(region, "x, y");
        assert_eq!(region_start, lambda_start() + 1);
    }

    #[test]
    fn test_lambda_param_region_keeps_a_nested_parenthesis_inside_the_head() {
        let rope = Rope::from_str("(f : (i32) => i32, y) => y");
        let (region, _) = lambda_param_region(&rope, 0).expect("a balanced head");
        assert_eq!(region, "f : (i32) => i32, y");
    }

    #[test]
    fn test_lambda_param_region_refuses_an_unbalanced_head() {
        let rope = Rope::from_str("(x, y => x");
        assert_eq!(lambda_param_region(&rope, 0), None);
    }

    #[test]
    fn test_lambda_param_region_refuses_a_text_with_no_parenthesis() {
        let rope = Rope::from_str("foo;");
        assert_eq!(lambda_param_region(&rope, 0), None);
    }

    #[test]
    fn test_lambda_param_region_refuses_a_start_past_the_end() {
        let rope = Rope::from_str(LAMBDA_SOURCE);
        assert_eq!(lambda_param_region(&rope, PAST_THE_END), None);
    }

    #[test]
    fn test_lambda_param_region_refuses_a_head_past_the_scan_bound() {
        let long_name = "a".repeat(MAX_LAMBDA_HEAD_BYTES + 10);
        let rope = Rope::from_str(&format!("({long_name}) => 1"));
        assert_eq!(lambda_param_region(&rope, 0), None);
    }
}
