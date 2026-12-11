//! What the AST cannot rebuild, recovered from the source text.
//!
//! Three expression forms reach the lowering with their surface spelling
//! already lost: an integer literal keeps only its decoded value, so a mask
//! written `0xFFFFFFFF` would come back as a decimal; a zero-init `T[N]`
//! keeps its element type only as a synthesised default; and an `Error` node
//! keeps nothing at all. Each is read back out of the span instead of being
//! printed from the tree.
//!
//! Entry: the lowering context and a node whose span addresses `cx.src`.
//! Exit: a `Doc` of literal text, or the reconstruction's fallback when the
//! span does not line up on what was expected — never a panic, and never a
//! guess dressed as the author's spelling.

use axle_ast::expression::Expression;

use crate::doc::Doc;
use crate::lower::layout::verbatim::{slice_doc, verbatim_expr};
use crate::lower::LowerCtx;

/// Emit an integer literal exactly as written — preserving the `0x` / `0b`
/// / `0o` base and any `_` digit separators — by reading it back from the
/// source span. The AST keeps only the decoded `i64`, so re-printing `n`
/// would rewrite `0xFFFFFFFF` to `4294967295`; a mask must stay a mask.
/// Falls back to the decimal value if the span doesn't cover a literal.
pub(super) fn int_lit(cx: &LowerCtx, e: &Expression, n: i128) -> Doc {
    let (s, t) = (e.span.start() as usize, e.span.end() as usize);
    match cx.src.get(s..t) {
        Some(raw) if is_int_literal_text(raw) => Doc::text(raw.to_string()),
        _ => Doc::text(n.to_string()),
    }
}

/// Emit a floating literal exactly as written — keeping an exponent
/// (`1.0e30`) and trailing zeros — by reading it back from the source span.
/// The AST keeps only the `f64`, and printing it would expand `1.0e30` into
/// thirty-one digits, which re-parses to the same value but is not the
/// author's spelling. Falls back to the numeric form when the span does not
/// line up on a literal.
pub(super) fn float_lit(cx: &LowerCtx, e: &Expression, n: f64) -> Doc {
    let (s, t) = (e.span.start() as usize, e.span.end() as usize);
    match cx.src.get(s..t) {
        Some(raw) if is_float_literal_text(raw) => Doc::text(raw.to_string()),
        _ => Doc::text(super::atoms::float_to_text(n)),
    }
}

/// Whether `s` is the surface form of a floating literal: a leading digit
/// followed only by digits, a point, an exponent and its sign, or `_`.
fn is_float_literal_text(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_digit())
        && s.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-' | '_'))
}

/// Whether `s` is the surface form of an integer literal: a leading digit
/// followed only by digits, a base prefix letter (`x`/`b`/`o` and hex
/// digits), or `_` separators. Guards [`int_lit`] against a span that does
/// not line up on the literal token.
fn is_int_literal_text(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Reconstruct a `T[count]` / `T[count](value)` array constructor from the
/// source. Its AST loses the fidelity needed to rebuild it — a zero-init
/// form keeps the element type only as a synthesised default value, and
/// the constructor's span covers only the element-type token — so the
/// surface text is recovered directly: from the type token, balance the
/// `[ … ]` count and any following `( … )` fill.
pub(super) fn array_repeat_doc(cx: &LowerCtx, e: &Expression) -> Doc {
    let bytes = cx.src.as_bytes();
    let len = bytes.len();
    let start = e.span.start() as usize;
    let open = match (start..len).find(|&i| bytes[i] == b'[') {
        Some(i) => i,
        None => return verbatim_expr(cx, e),
    };
    let mut end = match balanced(bytes, open, b'[', b']') {
        Some(i) => i,
        None => return verbatim_expr(cx, e),
    };
    let mut k = end;
    while k < len && (bytes[k] == b' ' || bytes[k] == b'\t') {
        k += 1;
    }
    if k < len && bytes[k] == b'(' {
        if let Some(close) = balanced(bytes, k, b'(', b')') {
            end = close;
        }
    }
    match cx.src.get(start..end) {
        Some(slice) => slice_doc(slice.trim()),
        None => verbatim_expr(cx, e),
    }
}

/// Index just past the delimiter that closes the `open`/`close` pair
/// opened at byte `from` (which must hold `open`), balancing nesting.
fn balanced(bytes: &[u8], from: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == open {
            depth += 1;
        } else if bytes[i] == close {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}
