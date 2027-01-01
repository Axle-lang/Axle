//! `textDocument/semanticTokens/{full,range}` — the colour of every word.
//!
//! ```text
//!  text ─► tokens ─► painter ─► encode ─► the wire
//!                      ▲
//!                 known names ◄─ the last program analysed
//! ```
//!
//! The role of a word is read off the place it stands in, one token after the other
//! ([`painter`], [`name_role`]). The program is asked only what the text cannot say:
//! which kind of type a name declared elsewhere is, which bare name is a constant
//! ([`names`]). Three properties follow:
//!
//! - two tokens never overlap, and none covers more than one word;
//! - a name has one colour wherever it is written, a declaration, a read, an
//!   assignment or a label;
//! - the colours are there before the first analysis and stay while the author
//!   types.
//!
//! Module layout:
//! - [`legend`] — the `Tok` / `Mod` enums and the legend advertised from them;
//! - [`role`] — a kind with its modifiers, what a colour depends on;
//! - [`code`] — the tokens with their neighbours and their groups;
//! - [`scopes`] — the open brackets and the bindings in sight;
//! - [`keywords`], [`imports`], [`names`], [`name_role`] — the rules;
//! - [`painter`] — the pass;
//! - [`encode`] — lines, UTF-16 columns and deltas.

mod code;
mod encode;
mod imports;
mod keywords;
mod legend;
mod name_role;
pub(crate) mod names;
mod painter;
mod role;
mod scopes;

pub use legend::{legend, token_modifiers, token_types};
use tower_lsp::lsp_types::{Range, SemanticTokens};

use axle_diagnostics::SourceId;

use crate::session::code_tokens::code_tokens;
use crate::session::document::Document;
use names::KnownNames;

/// `textDocument/semanticTokens/full` — every classifiable token in the
/// document.
pub fn tokens(doc: &Document) -> SemanticTokens {
    build(doc, None)
}

/// `textDocument/semanticTokens/range` — the tokens on any line that falls
/// inside `range`. Filtering is **line-granular**: a token on a boundary
/// line is kept regardless of its column, so the result is a superset of
/// the strict range (the client re-clips — the LSP spec permits this).
/// Shares the whole pass with the full request, so the two never disagree on a
/// colour or a position.
pub fn tokens_in_range(doc: &Document, range: Range) -> SemanticTokens {
    build(doc, Some(range))
}

fn build(doc: &Document, window: Option<Range>) -> SemanticTokens {
    let (text, _) = doc.doc_comments();
    let tokens = code_tokens(text, SourceId::ANONYMOUS);
    let unknown = KnownNames::default();
    let analyses = doc.name_analyses();
    let names = analyses
        .first()
        .map_or(&unknown, |(analysis, _)| analysis.known_names());
    SemanticTokens {
        result_id: None,
        data: encode::encode(text, &painter::paint(&tokens, names), window),
    }
}
