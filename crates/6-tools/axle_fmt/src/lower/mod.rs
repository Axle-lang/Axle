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
mod extern_block;
mod member_span;
mod members;
mod punct;
mod sequence;
pub mod stmts;

pub use punct::{authored_layout, punctuated, punctuated_kept, punctuated_with_trailing, Layout};
pub(crate) use sequence::{flat_width, lower_seq, lower_seq_spaced};
pub mod types;

use std::collections::HashMap;

use axle_ast::{Block, Program};

use crate::comments::Trivia;
use crate::config::FmtConfig;
use crate::doc::{concat, indent, text, Doc};

/// Largest width spread (longest minus shortest entry) within a run for which
/// columns are still aligned — used both for trailing comments and for field
/// `:` columns. Beyond it the padding on the short entries would be "abusive",
/// so each falls back to its natural width. Keeps `x = 1; // a` next to
/// `longCall(a, b); // b` from pushing the first comment 20 columns right.
pub(crate) const ALIGN_MAX_SPREAD: usize = 24;

/// What a sequence's entries are, which decides whether documentation above
/// an entry earns a blank line of its own.
///
/// A doc comment opens a documented *item*, so it is separated from the item
/// before it. Inside a block the same comment is a remark on the next
/// statement and stays exactly where the author put it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SeqLevel {
    /// A top-level declaration, an aggregate member, or an enum variant.
    Item,
    /// A statement within a brace-delimited block.
    Statement,
}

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
    /// Field-declaration `:`-alignment: maps a field's source start offset to
    /// the column its name part is padded to, so a run of sibling fields lines
    /// their `:` up. Empty unless an aggregate body populated it (see
    /// `members::populate_field_align_class` / `_struct`); a field not present pads to its own
    /// width (a single space before `:`).
    pub field_align: HashMap<u32, usize>,
    /// Columns of indentation the node being lowered will be emitted at.
    ///
    /// The [`Doc`] algebra is free of columns on purpose, and every decision
    /// the renderer takes is the renderer's. This is the one question asked
    /// before it runs: whether a node will fit on one line, which decides
    /// where its trailing comment goes — and a fit measured at column zero
    /// for a node that lands eight columns in is a wrong answer with nothing
    /// to catch it (see [`flat_width`]).
    pub indent_cols: usize,
    /// The node being lowered sits inside a `${…}` hole of a string literal.
    ///
    /// What is between the quotes is the literal's own text, so the two
    /// things the layout normally reads there mean nothing: a line the
    /// renderer would choose is an edit to the string, and a line the
    /// *author* left is not a layout they chose — it is whatever the bytes of
    /// the literal happen to hold.
    pub in_interpolation: bool,
}

impl LowerCtx<'_> {
    /// Lower the body of a braced construct, one indent level deeper.
    ///
    /// Depth is state rather than a parameter because what needs it is far
    /// from what knows it: a trailing comment's column is settled where the
    /// statement is lowered, and how deep that statement sits was settled by
    /// the block several calls above.
    pub(crate) fn indented<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.indent_cols += self.cfg.indent_width;
        let out = f(self);
        self.indent_cols = self.indent_cols.saturating_sub(self.cfg.indent_width);
        out
    }
}

/// Lower a whole program to a document.
///
/// The renderer guarantees a single trailing newline, so the program body
/// needs no explicit terminator here.
pub fn lower_program(cx: &mut LowerCtx, program: &Program) -> Doc {
    // Grouped first: an `extern "<abi>" from "<lib>" { … }` block reaches
    // the AST desugared into one declaration per member, and the library
    // it named has no other spelling. See [`extern_block`].
    let items = extern_block::group(&program.declarations, cx.src);
    lower_seq(
        cx,
        &items,
        extern_block::TopItem::span,
        extern_block::top_item_doc,
        u32::MAX,
        SeqLevel::Item,
    )
}

/// Lower a brace-delimited block. An empty block with no interior
/// comments collapses to `{}`; otherwise the statements (and any
/// comments among them) are indented between hard-broken braces.
pub fn lower_block(cx: &mut LowerCtx, block: &Block) -> Doc {
    let inner = cx.indented(|cx| {
        lower_seq(
            cx,
            &block.statements,
            |s| s.span,
            stmts::lower_stmt,
            block.span.end(),
            SeqLevel::Statement,
        )
    });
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

/// Count the blank lines immediately preceding byte offset `pos`, capped
/// at `max`. Walks back over the trailing run of whitespace and newlines
/// from the last non-blank byte: `n` newlines in that run means `n - 1`
/// blank lines. Anchoring on `pos` alone keeps the count correct across a
/// compound statement whose AST span under-covers its trailing block.
pub(crate) fn blank_lines_before(src: &str, pos: u32, max: usize) -> usize {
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

/// Byte offset just past the `}` that closes the first `{` at or after
/// `start`, balancing nesting and ignoring braces inside `"…"` / `'…'`
/// literals and `//` / `/* … */` comments. `None` if no balanced `{ … }`
/// follows. Used to recover a declaration's full source extent when its AST
/// span covers only the leading keyword.
pub(crate) fn brace_balanced_end(src: &str, start: u32) -> Option<u32> {
    let b = src.as_bytes();
    let n = b.len();
    let mut i = start as usize;
    let mut depth: i32 = 0;
    let mut opened = false;
    while i < n {
        match b[i] {
            b'"' | b'\'' => {
                let q = b[i];
                i += 1;
                while i < n && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'/' if i + 1 < n && b[i + 1] == b'/' => {
                while i < n && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < n && b[i + 1] == b'*' => {
                i += 2;
                while i + 1 < n && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
            }
            b'{' => {
                depth += 1;
                opened = true;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                i += 1;
                if opened && depth == 0 {
                    return Some(i as u32);
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// Emit the source bytes `start..end` verbatim, split into hard-broken
/// lines so the [`Doc`] never carries an embedded newline. Used for surface
/// constructs the formatter does not yet reconstruct (a `trait` body's
/// `impl Self` table) — preserving them exactly rather than dropping them.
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
        parts.push(text(line.trim_end().to_string()));
    }
    concat(parts)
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
            field_align: HashMap::new(),
            indent_cols: 0,
            in_interpolation: false,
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
