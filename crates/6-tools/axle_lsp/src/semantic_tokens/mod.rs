//! `textDocument/semanticTokens/{full,range}` — colour every classifiable
//! token in the document.
//!
//! The provider walks the resolved HIR (and the program's type table)
//! emitting one token per span whose *role* sema already decided: a `Local`
//! read is a variable, a `Call` to a `Method` is a method, a `class Foo`
//! head is a class declaration. It owns no semantic logic — it transcribes
//! HIR facts into legend indices.
//!
//! The wire format is a flat `Vec<u32>` of 5-tuples
//! `(deltaLine, deltaChar, length, tokenType, tokenModifiers)` where the
//! first tuple is absolute and subsequent ones are deltas — handled by
//! [`encode::encode_tokens`].
//!
//! A second, lexical layer ([`lexical`]) paints what no HIR node stands for —
//! keywords, primitive types, annotations, and type names written in type
//! position — from a re-lex of the document. It runs after the HIR walk and
//! never replaces a token sema decided.
//!
//! Module layout:
//! - [`legend`] — the `Tok` / `Mod` SSOT enums + the advertised legend;
//! - [`collector`] — the HIR walker + span filtering + `::`-path splitting;
//! - [`exprs`] — per-`HirExprKind` colouring (use sites);
//! - [`decls`] — declaration colouring (type heads, fields, params, …);
//! - [`bindings`] — the `var` locals and `mut` parameters of a function;
//! - [`lexical`] — keyword / primitive / annotation / type-name colouring;
//! - [`encode`] — UTF-16 resolution + delta compression.
//!
//! **Scope discipline.** `Call` / `StructInit` / `ScopedPath` HIR nodes
//! carry a span covering the *whole expression* (parens + args + receiver).
//! Sema exposes `HirCallExpr.callee_span` and `HirStructInit.name_span` so
//! the collector emits a token strictly on the identifier; the recursive
//! walker handles each argument / field separately by its own kind.

mod bindings;
mod collector;
mod decls;
mod encode;
mod exprs;
mod legend;
mod lexical;

use collector::TokenCollector;
pub use legend::{legend, token_modifiers, token_types};
use tower_lsp::lsp_types::{Range, SemanticTokens};

use axle_hir::HirVisit;

use crate::document::Document;

/// `textDocument/semanticTokens/full` — every classifiable token in the
/// document.
pub fn tokens(doc: &Document) -> SemanticTokens {
    build(doc, None)
}

/// `textDocument/semanticTokens/range` — the tokens on any line that falls
/// inside `range`. Filtering is **line-granular**: a token on a boundary
/// line is kept regardless of its column, so the result is a superset of
/// the strict range (the client re-clips — the LSP spec permits this).
/// Shares the full walk and the UTF-16 encoding, so a range request and a
/// full request never disagree on a token's colour or position.
pub fn tokens_in_range(doc: &Document, range: Range) -> SemanticTokens {
    build(doc, Some(range))
}

fn build(doc: &Document, range: Option<Range>) -> SemanticTokens {
    let Some(report) = &doc.report else {
        return SemanticTokens::default();
    };
    let Some(analysis) = &report.analysis else {
        return SemanticTokens::default();
    };
    let mut collector = TokenCollector::new(report.source_id, &analysis.hir, &doc.rope);
    // Drive through `visit_program` (not the free `walk_hir_program`) so the
    // collector's override colours type-defs / globals before the body walk.
    HirVisit::visit_program(&mut collector, &analysis.hir);
    SemanticTokens {
        result_id: None,
        data: encode::encode_tokens(&collector.raw, &report.source_map, range),
    }
}
