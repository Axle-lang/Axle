//! Quick fix for the never-reassigned `var` lint: the `var` before the flagged
//! binding becomes a `let`, so `var x` reads `let x`.
//!
//! The `var` keyword and the identifier come from the lexer's tokens over the
//! diagnostic's range ([`BindingSite`]) — the lint reports the whole
//! declaration, whose first token is the `var`, so no text before the range is
//! searched for it.

use tower_lsp::lsp_types::{CodeAction, Diagnostic, TextEdit, Url};

use axle_diagnostics::Span;
use axle_lexer::token::kw;

use super::binding_site::{BindingSite, DeclKeyword, KeywordSite};
use super::edit::CodeActionBuilder;
use crate::session::document::Document;

/// The `var` -> `let` fix for one `axle.unused-var` diagnostic; empty when the
/// binding is not introduced by a `var`.
pub(crate) fn actions(doc: &Document, diag: &Diagnostic, uri: &Url) -> Vec<CodeAction> {
    let Some(site) = BindingSite::of_diagnostic(doc, diag) else {
        return Vec::new();
    };
    let Some(KeywordSite {
        kind: DeclKeyword::Var,
        span: keyword,
    }) = site.keyword
    else {
        return Vec::new();
    };
    // `var x` -> `let x`: everything from the `var` up to the identifier is
    // replaced by `let `, so the rewrite leaves a single space and no gap.
    let replaced = Span::with_source(keyword.source(), keyword.start(), site.name_span.start());
    let Some(range) = doc.lsp_range_of(replaced) else {
        return Vec::new();
    };
    let rewrite = TextEdit {
        range,
        new_text: kw::LET.to_string() + " ",
    };
    vec![CodeActionBuilder::quick_fix("Make it a `let`")
        .fixing(diag)
        .editing(uri, vec![rewrite])
        .build()]
}
