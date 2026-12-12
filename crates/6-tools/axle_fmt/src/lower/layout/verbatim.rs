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
//! author's spelling. A range that does not address the source emits nothing
//! and is recorded on the context ([`LowerCtx::note_unusable_span`]), so the
//! driver refuses the file with the range named instead of letting the gate
//! report the missing text as a token drift. The caller drains any comment the
//! slice already contains from the trivia cursor, so nothing is re-emitted
//! twice.

use crate::doc::Doc;
use crate::lower::LowerCtx;

/// Emit the source bytes `start..end` verbatim, split into hard-broken
/// lines so the [`Doc`] never carries an embedded newline. A line keeps its
/// trailing whitespace, since it may sit inside a string literal that spans
/// lines; only the `\r` of a CRLF terminator goes, so the output's line endings
/// stay the formatter's.
pub(crate) fn verbatim_lines(cx: &LowerCtx, start: u32, end: u32) -> Doc {
    match cx.src.get(start as usize..end as usize) {
        Some(slice) => slice_doc(slice),
        None => {
            cx.note_unusable_span(start, end);
            Doc::Nil
        }
    }
}

/// A source slice as hard-broken lines. A [`Doc`] text never holds a
/// newline: one left inside would be expanded to the file's line ending a
/// second time when a CRLF source is written back.
pub(in crate::lower) fn slice_doc(slice: &str) -> Doc {
    let mut parts: Vec<Doc> = Vec::new();
    for (i, line) in slice.split('\n').enumerate() {
        if i > 0 {
            parts.push(Doc::HardLine);
        }
        parts.push(Doc::Verbatim(
            line.strip_suffix('\r').unwrap_or(line).to_string(),
        ));
    }
    Doc::concat(parts)
}

/// Emit one expression's source slice verbatim, trimmed — the last-resort
/// fallback for a shape the AST cannot reconstruct when even its span is
/// unusable.
pub(in crate::lower) fn verbatim_expr(cx: &LowerCtx, e: &axle_ast::expression::Expression) -> Doc {
    let (start, end) = (e.span.start(), e.span.end());
    match cx.src.get(start as usize..end as usize) {
        Some(slice) => slice_doc(slice.trim()),
        None => {
            cx.note_unusable_span(start, end);
            Doc::Nil
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashMap;

    use crate::comments::Trivia;
    use crate::config::FmtConfig;
    use crate::lower::UnusableSpan;

    fn context<'a>(cfg: &'a FmtConfig, src: &'a str) -> LowerCtx<'a> {
        LowerCtx {
            cfg,
            src,
            trivia: Trivia::scan(src),
            decl_field_cols: HashMap::new(),
            indent_cols: 0,
            in_interpolation: false,
            span_fault: Cell::new(None),
        }
    }

    #[test]
    fn test_verbatim_lines_records_an_inverted_range() {
        let cfg = FmtConfig::default();
        let cx = context(&cfg, "fn f() {}");
        assert_eq!(verbatim_lines(&cx, 5, 2), Doc::Nil);
        assert_eq!(cx.span_fault.get(), Some(UnusableSpan { start: 5, end: 2 }));
    }

    #[test]
    fn test_verbatim_lines_records_a_range_inside_a_character_and_keeps_the_first() {
        let cfg = FmtConfig::default();
        let cx = context(&cfg, "é;");
        assert_eq!(verbatim_lines(&cx, 1, 3), Doc::Nil);
        assert_eq!(verbatim_lines(&cx, 0, 99), Doc::Nil);
        assert_eq!(cx.span_fault.get(), Some(UnusableSpan { start: 1, end: 3 }));
    }

    #[test]
    fn test_verbatim_lines_leaves_the_fault_clear_for_a_valid_range() {
        let cfg = FmtConfig::default();
        let cx = context(&cfg, "fn f() {}");
        assert_ne!(verbatim_lines(&cx, 0, 9), Doc::Nil);
        assert_eq!(cx.span_fault.get(), None);
    }

    #[test]
    fn test_slice_doc_splits_a_crlf_slice_into_hard_lines() {
        let doc = slice_doc("i32[\r\n3]");
        assert_eq!(
            doc,
            Doc::concat(vec![
                Doc::Verbatim("i32[".to_string()),
                Doc::HardLine,
                Doc::Verbatim("3]".to_string()),
            ])
        );
        assert!(!doc.render(&FmtConfig::default()).contains('\r'));
    }

    #[test]
    fn test_slice_doc_keeps_a_single_line_as_one_piece() {
        assert_eq!(
            slice_doc("i32[3]"),
            Doc::concat(vec![Doc::Verbatim("i32[3]".to_string())])
        );
    }
}
