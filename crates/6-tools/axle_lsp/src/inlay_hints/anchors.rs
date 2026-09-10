//! Source-anchoring helpers for [`super`]'s inlay-hint collector.
//!
//! Pure functions over the document rope: they turn a HIR span into the
//! byte offset a hint attaches to (the `=` of a `let`, the name-end of a
//! lambda parameter) and scan a lambda head's `(…)` region out of the
//! source. No LSP state — the collector owns the walk; this module owns the
//! byte arithmetic.

use ropey::Rope;
use tower_lsp::lsp_types::{InlayHint, InlayHintKind, InlayHintLabel, Position};

use axle_diagnostics::{SourceMap, Span};
use axle_hir::{HirProgram, HirVariableDecl};

use crate::conversions::to_tower_range;
use crate::render::render_type;

/// A `: T` type hint on an inferred `let` / `const` declaration, anchored
/// just before the assignment `=`. `None` when the declaration has no
/// initializer, already spells its type, or the anchor can't be mapped to
/// an LSP position.
pub(super) fn build_hint(
    stmt_span: Span,
    decl: &HirVariableDecl,
    rope: &Rope,
    source_map: &SourceMap,
    hir: &HirProgram,
) -> Option<InlayHint> {
    // Anchor the hint just before the assignment `=`. Bound the search
    // to the declaration's left-hand side — statement start up to the
    // initializer's start — so the only `=` it can find is the
    // assignment one. A `=` inside a string / char literal on the RHS
    // (`let s = "a=b";`) lives past `lhs_end` and can't be mistaken for
    // it. Without an initializer there's no `=`, hence no hint.
    let lhs_end = decl.init.as_ref().map(|e| e.span.start())?;
    let head = rope_slice(rope, stmt_span.start(), lhs_end)?;
    let eq_off = head.find('=')?;
    // Skip a declaration that already carries an explicit type: in the
    // `let`/`const` grammar the only `:` before the `=` is the
    // type-annotation separator (`let x : i64 = …`). Inferred
    // declarations (`let x = …`) have none, and only those get a hint —
    // otherwise the label would just echo the type already on screen.
    if head.get(..eq_off).is_some_and(|h| h.contains(':')) {
        return None;
    }
    let ty = &decl.ty;
    // A zero-width span at the `=` byte; the hint renders just before it.
    // Drop the hint (rather than mis-anchor at column 0) if the offset
    // can't be represented — unreachable for a real LHS, but cheap.
    let anchor_byte = stmt_span.start() + u32::try_from(eq_off).ok()?;
    let anchor_span = Span::with_source(stmt_span.source(), anchor_byte, anchor_byte);
    let range_start = to_tower_range(source_map.span_to_lsp_range(anchor_span)?).start;
    let ty_str = render_type(hir, ty);

    Some(InlayHint {
        position: Position {
            line: range_start.line,
            character: range_start.character,
        },
        label: InlayHintLabel::String(format!(": {} ", ty_str)),
        kind: Some(InlayHintKind::TYPE),
        text_edits: None,
        tooltip: None,
        padding_left: None,
        padding_right: None,
        data: None,
    })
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
/// expression's start after hoisting); the rope is scanned forward from it
/// tracking bracket depth — a `(`/`)` in the body can't close the list
/// early, and the matching `)` ends it. `None` for a lambda with no
/// parenthesised head, or an unbalanced one within the scan bound.
pub(super) fn lambda_param_region(rope: &Rope, span_start: u32) -> Option<(String, u32)> {
    let start = span_start as usize;
    if start >= rope.len_bytes() {
        return None;
    }
    let mut byte = 0usize; // byte offset within the slice, from `start`
    let mut open_at: Option<usize> = None; // slice offset of the head `(`
    let mut depth = 0i32;
    let mut region = String::new();
    for c in rope.byte_slice(start..).chars() {
        match c {
            '(' => {
                depth += 1;
                open_at.get_or_insert(byte);
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    let region_start = u32::try_from(start + open_at? + 1).ok()?;
                    return Some((region, region_start));
                }
            }
            _ => {}
        }
        // Accumulate everything strictly inside the head parens.
        if open_at.is_some_and(|o| byte > o) {
            region.push(c);
        }
        byte += c.len_utf8();
        if byte > MAX_LAMBDA_HEAD_BYTES {
            return None;
        }
    }
    None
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
