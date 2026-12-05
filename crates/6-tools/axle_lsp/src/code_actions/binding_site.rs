//! Where the identifier of an unused-binding diagnostic sits in the source.
//!
//! The lint's range is the declaration, not the name: a local's range is its
//! whole `let … ;` statement and a parameter's starts at its `mut` / `own`
//! prefix. A quick fix that edits "the name" therefore reads the name's own
//! range off the lexer's tokens — the keywords that open a declaration are
//! keyword tokens, never identifiers, so the first identifier is the binding.
//! Reading tokens (not the message wording) also keeps the fix working when
//! the lint text is reworded.
//!
//! Entry: a diagnostic's range over the live rope. Exit: the binding's name,
//! its byte span, and the `let` / `var` / `const` keyword that introduces it
//! when there is one — otherwise the binding is a parameter.

use ropey::Rope;
use tower_lsp::lsp_types::{Diagnostic, Range};

use axle_diagnostics::{SourceId, Span};
use axle_lexer::{tokenize_recovering, SpannedToken, Token};

use crate::session::conversions;
use crate::session::document::Document;

/// The keyword that introduces a local binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeclKeyword {
    Let,
    Var,
    Const,
}

/// A binding keyword and where it is written.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KeywordSite {
    pub kind: DeclKeyword,
    pub span: Span,
}

/// The binding a diagnostic flags.
#[derive(Debug, Clone)]
pub(crate) struct BindingSite {
    /// The identifier as written.
    pub name: String,
    /// Byte span of the identifier alone.
    pub name_span: Span,
    /// The introducing keyword; `None` for a parameter.
    pub keyword: Option<KeywordSite>,
    /// Byte offset where the diagnostic's range begins — the statement start
    /// for a local.
    pub range_start: u32,
}

impl BindingSite {
    /// The binding `diag` flags, located in `doc`. `None` when there is no
    /// analysis to anchor offsets to, the range is not a slice of the buffer,
    /// or no binding identifier opens it.
    pub(crate) fn of_diagnostic(doc: &Document, diag: &Diagnostic) -> Option<Self> {
        let source = doc.report.as_ref()?.source_id;
        let start = conversions::position_to_offset(&doc.rope, diag.range.start)?;
        let end = conversions::position_to_offset(&doc.rope, diag.range.end)?;
        Self::locate(&doc.rope, source, start, end)
    }

    fn locate(rope: &Rope, source: SourceId, start: u32, end: u32) -> Option<Self> {
        let text = rope.get_byte_slice(start as usize..end as usize)?;
        let (tokens, _) = tokenize_recovering(&text.to_string(), SourceId::ANONYMOUS);
        let origin = SliceOrigin {
            source,
            base: start,
        };
        let mut keyword = None;
        let mut name = None;
        for token in &tokens {
            match &token.token {
                Token::Let | Token::Var | Token::Const => {
                    keyword = DeclKeyword::spelled_by(&token.token)
                        .and_then(|kind| kind.site_at(origin, token));
                }
                Token::Mut | Token::Own | Token::Pub => {}
                Token::Identifier(spelling) => {
                    name = Some((spelling.clone(), origin.shifted(token)?));
                    break;
                }
                _ => return None,
            }
        }
        let (name, name_span) = name?;
        let keyword = keyword.or_else(|| KeywordSite::before(rope, source, start));
        Some(Self {
            name,
            name_span,
            keyword,
            range_start: start,
        })
    }

    /// `true` for a local (introduced by `let` / `var` / `const`), `false`
    /// for a parameter.
    pub(crate) fn is_local(&self) -> bool {
        self.keyword.is_some()
    }
}

/// A lexed slice of the buffer: tokens carry offsets relative to the slice, and
/// the slice's own start moves them back to buffer-absolute ones.
#[derive(Debug, Clone, Copy)]
struct SliceOrigin {
    source: SourceId,
    base: u32,
}

impl SliceOrigin {
    /// `token`'s span moved from slice-relative to buffer-absolute offsets.
    fn shifted(self, token: &SpannedToken) -> Option<Span> {
        Some(Span::with_source(
            self.source,
            self.base.checked_add(token.span.start())?,
            self.base.checked_add(token.span.end())?,
        ))
    }
}

impl DeclKeyword {
    /// The keyword `token` spells, written in the slice at `origin`.
    fn site_at(self, origin: SliceOrigin, token: &SpannedToken) -> Option<KeywordSite> {
        Some(KeywordSite {
            kind: self,
            span: origin.shifted(token)?,
        })
    }

    /// The binding keyword `token` is, when it is one.
    fn spelled_by(token: &Token) -> Option<Self> {
        match token {
            Token::Let => Some(Self::Let),
            Token::Var => Some(Self::Var),
            Token::Const => Some(Self::Const),
            _ => None,
        }
    }
}

impl KeywordSite {
    /// The binding keyword that ends the text before `start` on its line — how
    /// a range that begins at the identifier (rather than at the statement)
    /// still finds its `let` / `var`.
    fn before(rope: &Rope, source: SourceId, start: u32) -> Option<Self> {
        let (_, line) = conversions::LspLines::containing(rope, start as usize)?;
        let line_start = line.start;
        let head = rope.get_byte_slice(line_start..start as usize)?;
        let (tokens, _) = tokenize_recovering(&head.to_string(), SourceId::ANONYMOUS);
        let last = tokens
            .iter()
            .rev()
            .find(|t| !matches!(t.token, Token::Eof))?;
        let kind = DeclKeyword::spelled_by(&last.token)?;
        let origin = SliceOrigin {
            source,
            base: u32::try_from(line_start).ok()?,
        };
        kind.site_at(origin, last)
    }
}

impl Document {
    /// The LSP range of `span`, through the source map of the current report
    /// (the one UTF-16-aware conversion).
    pub(crate) fn lsp_range_of(&self, span: Span) -> Option<Range> {
        let report = self.report.as_ref()?;
        Some(conversions::to_tower_range(
            report.source_map.span_to_lsp_range(span)?,
        ))
    }
}
