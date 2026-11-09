//! Verbatim re-emission — the one place a source slice crosses into the
//! output un-reconstructed.
//!
//! A construct the lowering cannot rebuild from the AST is sliced back out
//! of the source instead of being guessed at: a whole `trait` (whose impl
//! blocks the AST does not carry), a `@derive` class (whose methods the
//! parser synthesised in place), an `Error` node (which keeps nothing), a
//! region a `// fmt: off` directive fenced off, or a construct whose span
//! does not line up on the expected shape. Preserved exactly rather than
//! dropped or invented. A slice runs to the end of the declaration's extent,
//! which the parser records through the `;` or the closing `}`.
//!
//! Entry: a `&LowerCtx` whose `src` the slice offsets address. Exit: a
//! `Doc` of literal text — never a panic, and never a guess dressed as the
//! author's spelling. The caller drains any comment the slice already
//! contains from the trivia cursor, so nothing is re-emitted twice.

use crate::doc::{concat, text, Doc};
use crate::lower::LowerCtx;

/// Emit the source bytes `start..end` verbatim, split into hard-broken
/// lines so the [`Doc`] never carries an embedded newline. A line keeps its
/// trailing whitespace, since it may sit inside a string literal that spans
/// lines; only the `\r` of a CRLF terminator goes, so the output's line endings
/// stay the formatter's.
pub(crate) fn verbatim_lines(cx: &LowerCtx, start: u32, end: u32) -> Doc {
    let slice = match cx.src.get(start as usize..end as usize) {
        Some(s) => s,
        None => return Doc::Nil,
    };
    let mut parts: Vec<Doc> = Vec::new();
    for (i, line) in slice.split('\n').enumerate() {
        if i > 0 {
            parts.push(Doc::HardLine);
        }
        parts.push(Doc::Verbatim(
            line.strip_suffix('\r').unwrap_or(line).to_string(),
        ));
    }
    concat(parts)
}

/// Emit one expression's source slice verbatim, trimmed — the last-resort
/// fallback for a shape the AST cannot reconstruct when even its span is
/// unusable.
pub(super) fn verbatim_expr(cx: &LowerCtx, e: &axle_ast::Expression) -> Doc {
    let (start, end) = (e.span.start() as usize, e.span.end() as usize);
    match cx.src.get(start..end) {
        Some(slice) => text(slice.trim().to_string()),
        None => Doc::Nil,
    }
}
