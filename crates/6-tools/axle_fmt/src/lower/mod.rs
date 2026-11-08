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

mod align;
mod braces;
pub mod decls;
pub mod exprs;
mod punct;
mod sequence;
pub mod stmts;
mod uses;
mod verbatim;

pub(crate) use align::run_column;
pub use punct::{
    authored_layout, braced_list, bracketed_list, filled, filled_list, punctuated, punctuated_kept,
    punctuated_with, Layout,
};
pub(crate) use sequence::{flat_width, lower_seq, lower_seq_spaced, Separation};
pub mod types;

use std::collections::HashMap;

use axle_ast::{Block, Program};

use crate::comments::Trivia;
use crate::config::FmtConfig;
use crate::doc::{concat, indent, text, Doc};

/// What a sequence's entries are, which decides whether documentation above
/// an entry earns a blank line of its own.
///
/// A doc comment opens a documented *item*, so it is separated from the item
/// before it. Inside a block the same comment is a remark on the next
/// statement and stays exactly where the author put it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SeqLevel {
    /// A top-level declaration, an aggregate member, or an enum method.
    Item,
    /// An enum variant: documentation above it is its own remark, so it does
    /// not force a blank line between two variants the author wrote together.
    Variant,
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
    /// `members::populate_decl_field_cols_class` / `_struct`); a field not present
    /// pads to its own width (a single space before `:`).
    pub decl_field_cols: HashMap<u32, usize>,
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
    // it named has no other spelling. See [`decls::extern_block`].
    let mut items = decls::extern_block::group(&program.declarations, cx.src);
    let extents: Vec<(u32, u32)> = items
        .iter()
        .map(|item| (item.span().start(), item.span().end()))
        .collect();
    cx.trivia.discard_regions_inside(&extents);
    let sorted = uses::sort_runs(&mut items, cx);
    let cfg = cx.cfg;
    lower_seq_spaced(
        cx,
        &items,
        decls::extern_block::TopItem::span,
        top_item_doc,
        u32::MAX,
        |prev, cur| sorted.separation(prev, cur, &cfg.use_layers),
        SeqLevel::Item,
    )
}

/// Lower one top-level item, honouring the `// fmt: off` / `// fmt-ignore`
/// regions: an item whose span meets one is sliced back out of the source
/// instead of reconstructed. Item granularity is the contract — the
/// constructs the directives guard (a SPIR-V table, a LUT, an atlas) are
/// declarations, and per-statement slicing inside a block would have to
/// re-indent the slice's lines to the block's own depth, which no byte
/// scanner can do faithfully.
fn top_item_doc(cx: &mut LowerCtx, item: &decls::extern_block::TopItem) -> Doc {
    let span = item.span();
    if cx.trivia.is_fmt_off(span.start()) {
        return verbatim_item(cx, span);
    }
    decls::extern_block::top_item_doc(cx, item)
}

/// Re-emit a top-level item's exact source text, from its first token (ahead
/// of the annotations and `pub`) through its last. Drains the interior comments
/// from the cursor (the slice already contains them) so they are not re-emitted
/// before the following item.
fn verbatim_item(cx: &mut LowerCtx, extent: axle_ast::Span) -> Doc {
    let doc = verbatim::verbatim_lines(cx, extent.start(), extent.end());
    let _ = cx.trivia.take_before(extent.end());
    doc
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
            decl_field_cols: HashMap::new(),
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
