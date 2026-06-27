//! AST → [`Doc`] lowering.
//!
//! Each submodule owns one slice of the language taxonomy: [`decls`]
//! (top-level items + class members), [`stmts`] (statement forms),
//! [`exprs`] (expressions), [`types`] (type syntax). They share the
//! [`LowerCtx`] carrier (config + source + the comment cursor) and the
//! sequencing helpers below, which interleave recovered comments and
//! source-faithful blank lines between sibling nodes.
//!
//! Entry invariant: an [`axle_ast::Program`] parsed from `src`, plus a
//! freshly-scanned [`Trivia`]. Exit invariant: a [`Doc`] whose every
//! comment has been drained from the cursor exactly once.

pub mod aggregates;
pub mod decls;
pub mod exprs;
pub mod stmts;
pub mod types;

use crate::comments::{comment_doc, Trivia};
use crate::config::FmtConfig;
use crate::doc::{concat, group, if_break, indent, join, text, Doc};
use axle_ast::{Block, Program, Span};

/// Threaded lowering state: the resolved config, the verbatim source (for
/// blank-line gaps), and the source-ordered comment cursor.
pub struct LowerCtx<'a> {
    /// Fully-resolved formatter configuration.
    pub cfg: &'a FmtConfig,
    /// The verbatim source — only read to count blank lines between
    /// sibling nodes, never re-parsed.
    pub src: &'a str,
    /// The comment cursor, drained in source order as nodes are emitted.
    pub trivia: Trivia,
}

/// Lower a whole program to a document.
///
/// The renderer guarantees a single trailing newline, so the program body
/// needs no explicit terminator here.
pub fn lower_program(cx: &mut LowerCtx, program: &Program) -> Doc {
    lower_seq(
        cx,
        &program.declarations,
        |d| d.span,
        decls::lower_decl,
        u32::MAX,
    )
}

/// Lower a brace-delimited block. An empty block with no interior
/// comments collapses to `{}`; otherwise the statements (and any
/// comments among them) are indented between hard-broken braces.
pub fn lower_block(cx: &mut LowerCtx, block: &Block) -> Doc {
    let inner = lower_seq(
        cx,
        &block.statements,
        |s| s.span,
        stmts::lower_stmt,
        block.span.end(),
    );
    if let Doc::Concat(parts) = &inner {
        if parts.is_empty() {
            return text("{}");
        }
    }
    concat(vec![
        text("{"),
        indent(concat(vec![Doc::HardLine, inner])),
        Doc::HardLine,
        text("}"),
    ])
}

/// Emit a sequence of sibling nodes with their interleaved comments and
/// blank lines, draining every comment that begins before `end_pos`.
///
/// The per-node separator preserves up to `max_blank_lines` of the user's
/// original spacing so deliberate grouping survives a reformat; the first
/// node never carries a leading separator.
pub(crate) fn lower_seq<T>(
    cx: &mut LowerCtx,
    items: &[T],
    span_of: impl Fn(&T) -> Span,
    lower_one: impl Fn(&mut LowerCtx, &T) -> Doc,
    end_pos: u32,
) -> Doc {
    let mut parts: Vec<Doc> = Vec::new();
    let mut first = true;
    let max_blank = cx.cfg.max_blank_lines;

    for item in items {
        let node_start = span_of(item).start();
        for c in cx.trivia.take_before(node_start) {
            let blanks = blank_lines_before(cx.src, c.start, max_blank);
            push_sep(&mut parts, &mut first, blanks);
            parts.push(comment_doc(&c));
        }
        let blanks = blank_lines_before(cx.src, node_start, max_blank);
        push_sep(&mut parts, &mut first, blanks);
        parts.push(lower_one(cx, item));
    }

    for c in cx.trivia.take_before(end_pos) {
        let blanks = blank_lines_before(cx.src, c.start, max_blank);
        push_sep(&mut parts, &mut first, blanks);
        parts.push(comment_doc(&c));
    }

    concat(parts)
}

/// Push the separator before a unit: nothing before the first, otherwise
/// one hard break plus `blanks` extra blank lines.
fn push_sep(parts: &mut Vec<Doc>, first: &mut bool, blanks: usize) {
    if *first {
        *first = false;
        return;
    }
    parts.push(Doc::HardLine);
    for _ in 0..blanks {
        parts.push(Doc::HardLine);
    }
}

/// Count the blank lines immediately preceding byte offset `pos`, capped
/// at `max`. Walks back over the trailing run of whitespace and newlines
/// from the last non-blank byte: `n` newlines in that run means `n - 1`
/// blank lines. Anchoring on `pos` alone keeps the count correct across a
/// compound statement whose AST span under-covers its trailing block.
fn blank_lines_before(src: &str, pos: u32, max: usize) -> usize {
    let bytes = src.as_bytes();
    let mut i = (pos as usize).min(bytes.len());
    let mut newlines = 0usize;
    while i > 0 {
        i -= 1;
        match bytes[i] {
            b'\n' => newlines += 1,
            b' ' | b'\t' | b'\r' => {}
            _ => break,
        }
    }
    newlines.saturating_sub(1).min(max)
}

/// A comma-separated list inside `open`/`close` delimiters that lays out
/// flat (`(a, b)`) or one-per-line when it overflows. No trailing comma:
/// the surface grammar rejects one in a call-argument / parameter / tuple
/// list, so this form stays universally valid.
pub fn punctuated(_cx: &LowerCtx, items: Vec<Doc>, open: &str, close: &str) -> Doc {
    punctuated_inner(items, open, close, false)
}

/// Like [`punctuated`], but emits a trailing comma on the broken form
/// when [`FmtConfig::trailing_comma`] is set. Used only where the grammar
/// accepts one — brace-delimited array and struct-literal lists.
pub fn punctuated_with_trailing(cx: &LowerCtx, items: Vec<Doc>, open: &str, close: &str) -> Doc {
    punctuated_inner(items, open, close, cx.cfg.trailing_comma)
}

/// Shared body of the two punctuated forms.
fn punctuated_inner(items: Vec<Doc>, open: &str, close: &str, trailing: bool) -> Doc {
    if items.is_empty() {
        return text(format!("{}{}", open, close));
    }
    let body = join(items, concat(vec![text(","), Doc::Line]));
    let tail = if trailing {
        if_break(text(","), Doc::Nil)
    } else {
        Doc::Nil
    };
    group(concat(vec![
        text(open),
        indent(concat(vec![Doc::SoftLine, body, tail])),
        Doc::SoftLine,
        text(close),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::layout;

    fn fmt(src: &str) -> String {
        let cfg = FmtConfig::default();
        let tokens = axle_lexer::tokenize(src).expect("lex");
        let program = axle_parser::parse(tokens).expect("parse");
        let mut cx = LowerCtx {
            cfg: &cfg,
            src,
            trivia: Trivia::scan(src),
        };
        layout(&lower_program(&mut cx, &program), &cfg)
    }

    #[test]
    fn test_empty_block_collapses_to_braces() {
        assert_eq!(fmt("fn f() : void {}\n"), "fn f() : void {}\n");
    }

    #[test]
    fn test_blank_lines_capped_at_max() {
        // Three blank lines between items collapse to the default cap of 1.
        let out = fmt("fn a() : void {}\n\n\n\nfn b() : void {}\n");
        assert_eq!(out, "fn a() : void {}\n\nfn b() : void {}\n");
    }
}
