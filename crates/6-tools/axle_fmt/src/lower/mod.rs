//! AST → [`Doc`] lowering.
//!
//! Each submodule owns one slice of the language taxonomy: [`decls`]
//! (top-level items + class members), [`stmts`] (statement forms),
//! [`exprs`] (expressions), [`decls::types`] (type syntax). They share the
//! [`LowerCtx`] carrier (config + source + the comment cursor) and the
//! sequencing helpers below, which interleave recovered comments and
//! source-faithful blank lines between sibling nodes.
//!
//! Entry invariant: an [`axle_ast::program::Program`] parsed from `src`, plus a
//! freshly-scanned [`Trivia`]. Exit invariant: a [`Doc`] whose every
//! comment has been drained from the cursor exactly once.

pub mod decls;
pub mod exprs;
mod layout;
pub mod stmts;

pub use layout::{authored_layout, Layout};
pub(crate) use layout::{lower_seq, lower_seq_spaced, run_column, Separation};

use std::cell::Cell;
use std::collections::HashMap;

use axle_ast::program::Program;
use axle_ast::statement::Block;

use crate::comments::{ItemExtent, Trivia};
use crate::config::FmtConfig;
use crate::doc::Doc;
use decls::uses::SortedRuns;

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
    /// to catch it (see [`Doc::flat_width`]).
    pub indent_cols: usize,
    /// The node being lowered sits inside a `${…}` hole of a string literal.
    ///
    /// What is between the quotes is the literal's own text, so the two
    /// things the layout normally reads there mean nothing: a line the
    /// renderer would choose is an edit to the string, and a line the
    /// *author* left is not a layout they chose — it is whatever the bytes of
    /// the literal happen to hold.
    pub in_interpolation: bool,
    /// The first source slice the lowering had to emit verbatim and could not
    /// read. Written only by [`LowerCtx::note_unusable_span`] (the verbatim
    /// emitters, which hold a shared context), read once by the driver after
    /// the lowering: a document built around a missing slice is not output.
    pub span_fault: Cell<Option<UnusableSpan>>,
}

/// A source range the lowering was asked to copy verbatim and that does not
/// address the source: inverted, past the end, or inside a character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnusableSpan {
    /// First byte of the range.
    pub start: u32,
    /// One past the last byte of the range.
    pub end: u32,
}

impl LowerCtx<'_> {
    /// Record that `start..end` could not be sliced. The first one wins: it is
    /// the nearest to the cause, and later ones are its consequences.
    pub(crate) fn note_unusable_span(&self, start: u32, end: u32) {
        if self.span_fault.get().is_none() {
            self.span_fault.set(Some(UnusableSpan { start, end }));
        }
    }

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
    let mut items = decls::extern_block::group(program);
    let extents: Vec<ItemExtent> = items
        .iter()
        .map(|item| ItemExtent {
            start: item.span().start(),
            end: item.span().end(),
        })
        .collect();
    cx.trivia.discard_regions_inside(&extents);
    let sorted = SortedRuns::from_sorting(&mut items, cx);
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
    let doc = layout::verbatim::verbatim_lines(cx, extent.start(), extent.end());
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
            return Doc::text("{}");
        }
    }
    Doc::concat(vec![
        Doc::text("{"),
        Doc::concat(vec![Doc::HardLine, inner]).indent(),
        Doc::HardLine,
        Doc::text("}"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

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
            span_fault: Cell::new(None),
        };
        lower_program(&mut cx, &program).render(&cfg)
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
