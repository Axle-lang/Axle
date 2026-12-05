//! Render compiler errors as `lsp_types::Diagnostic`.
//!
//! Every stage's error type exposes a `Span`; converting to an LSP
//! range goes through [`axle_diagnostics::SourceMap::span_to_lsp_range`].
//! Spans that can't be mapped (anonymous source id, or offsets past
//! the buffer end) fall back to a zero-length range at the document
//! origin — better than dropping the diagnostic.

pub mod lints;

use tower_lsp::lsp_types::{
    CodeDescription, Diagnostic, DiagnosticRelatedInformation, DiagnosticSeverity, DiagnosticTag,
    Location, NumberOrString, Position, Range, Url,
};

use axle_diagnostics::{SourceId, Span};

use axle_parser::ParseError;
use axle_sema::{SemanticError, SemanticErrorData};

use crate::session::analysis::AnalysisReport;
use crate::session::conversions;
use lints::Lint;

const AXLE_SOURCE: &str = "axle";

/// Stable documentation URL for Axle diagnostics — the error-reference
/// page. The published book has no per-code anchor, so every coded
/// diagnostic links to the catalogue rather than fabricating a fragment
/// that wouldn't resolve. Surfaced as the `code_description` a client
/// renders as a clickable "code" link beside the message.
const ERROR_DOCS_URL: &str =
    "https://github.com/Axle-lang/axle/blob/main/docs/public/errors/errors.md";

/// Wire code carried by a lexer error (lexer errors aren't `E`-coded; this
/// gives the diagnostic a stable, filterable identity + a docs link).
const LEX_CODE: &str = "lex";
/// Wire code carried by a parser error (same rationale as [`LEX_CODE`]).
const PARSE_CODE: &str = "parse";

/// The `code_description` link shared by every coded diagnostic.
fn error_docs() -> Option<CodeDescription> {
    Url::parse(ERROR_DOCS_URL)
        .ok()
        .map(|href| CodeDescription { href })
}

/// Collect every stage's errors into a single diagnostic list.
pub fn collect(report: &AnalysisReport) -> Vec<Diagnostic> {
    let mut out = Vec::with_capacity(
        report.lex_errors.len() + report.parse_errors.len() + report.semantic_errors.len(),
    );
    for e in &report.lex_errors {
        out.push(report.lex_diagnostic(e));
    }
    for e in &report.parse_errors {
        out.push(report.parse_diagnostic(e));
    }
    for e in &report.semantic_errors {
        out.push(report.semantic_diagnostic(e));
    }
    out
}

/// Collect only the errors located in `source` — the diagnostics to
/// publish for one file of a multi-file unit. In a single-file analysis
/// every error already shares the one source, so this matches [`collect`].
pub fn collect_for_source(report: &AnalysisReport, source: SourceId) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for e in &report.lex_errors {
        if e.span.source() == source {
            out.push(report.lex_diagnostic(e));
        }
    }
    for e in &report.parse_errors {
        if e.span.source() == source {
            out.push(report.parse_diagnostic(e));
        }
    }
    for e in &report.semantic_errors {
        if e.span.source() == source {
            out.push(report.semantic_diagnostic(e));
        }
    }
    // Editor lints (unused / unused-`mut`) — only when sema succeeded, so
    // the usage walk runs on a well-formed HIR.
    if let Some(analysis) = &report.analysis {
        for lint in lints::collect(&analysis.hir, source) {
            out.push(report.lint_diagnostic(&lint));
        }
    }
    out
}

/// The wire form of each stage's findings, built against the report's source
/// map so every span resolves in the file it belongs to.
impl AnalysisReport {
    fn lint_diagnostic(&self, lint: &Lint) -> Diagnostic {
        Diagnostic {
            range: self.range_of(&lint.span),
            severity: Some(lint.severity),
            code: Some(NumberOrString::String(lint.code.to_string())),
            code_description: error_docs(),
            source: Some(AXLE_SOURCE.into()),
            message: lint.message.clone(),
            related_information: None,
            tags: lint.unnecessary.then(|| vec![DiagnosticTag::UNNECESSARY]),
            data: None,
        }
    }

    fn lex_diagnostic(&self, e: &axle_lexer::LexError) -> Diagnostic {
        Diagnostic {
            range: self.range_of(&e.span),
            severity: Some(DiagnosticSeverity::ERROR),
            code: Some(NumberOrString::String(LEX_CODE.into())),
            code_description: error_docs(),
            source: Some(AXLE_SOURCE.into()),
            message: e.message.clone(),
            related_information: None,
            tags: None,
            data: None,
        }
    }

    fn parse_diagnostic(&self, e: &ParseError) -> Diagnostic {
        let message = match &e.hint {
            Some(h) => format!("{}\n  hint: {}", e.message, h),
            None => e.message.clone(),
        };
        Diagnostic {
            range: self.range_of(&e.span),
            severity: Some(DiagnosticSeverity::ERROR),
            code: Some(NumberOrString::String(PARSE_CODE.into())),
            code_description: error_docs(),
            source: Some(AXLE_SOURCE.into()),
            message,
            related_information: None,
            tags: None,
            data: None,
        }
    }

    fn semantic_diagnostic(&self, e: &SemanticError) -> Diagnostic {
        let message = match &e.hint {
            Some(h) => format!("{}\n  hint: {}", e.message, h),
            None => e.message.clone(),
        };
        Diagnostic {
            range: self.range_of(&e.span),
            severity: Some(DiagnosticSeverity::ERROR),
            code: Some(NumberOrString::String(e.code.stable_id().to_string())),
            code_description: error_docs(),
            source: Some(AXLE_SOURCE.into()),
            message,
            // The secondary labels sema attaches ("declared `i32` here", "first
            // moved here") become navigable related locations.
            related_information: self.related_from_labels(&e.labels),
            // Sema errors are never `Unnecessary` / `Deprecated`; only the
            // LSP lints (see `lint_diagnostic`) carry tags.
            tags: None,
            // Round-trip the structured payload through the client so
            // `code_actions` builds quick fixes off typed fields instead of
            // re-parsing the rendered message. `None` payloads stay absent.
            data: encode_data(&e.data),
        }
    }

    /// `relatedInformation` from a sema error's secondary labels — the
    /// "declared here" / "first moved here" locations the terminal renderer
    /// shows beneath the primary span. A label whose source has no editor URI
    /// (a synthesised span) is dropped; an all-dropped set yields `None`.
    fn related_from_labels(
        &self,
        labels: &[(Span, String)],
    ) -> Option<Vec<DiagnosticRelatedInformation>> {
        let items: Vec<_> = labels
            .iter()
            .filter_map(|(span, message)| {
                let uri = conversions::uri_for_source(&self.source_map, span.source())?;
                Some(DiagnosticRelatedInformation {
                    location: Location {
                        uri,
                        range: self.range_of(span),
                    },
                    message: message.clone(),
                })
            })
            .collect();
        (!items.is_empty()).then_some(items)
    }

    fn range_of(&self, span: &Span) -> Range {
        self.source_map
            .span_to_lsp_range(*span)
            .map(conversions::to_tower_range)
            .unwrap_or_else(|| Range {
                start: Position::new(0, 0),
                end: Position::new(0, 0),
            })
    }
}

/// Serialise a non-empty [`SemanticErrorData`] into the JSON the LSP
/// `Diagnostic.data` channel carries. `None` payloads (the common case)
/// produce no `data` so the wire stays lean.
fn encode_data(data: &SemanticErrorData) -> Option<serde_json::Value> {
    match data {
        SemanticErrorData::None => None,
        other => serde_json::to_value(other).ok(),
    }
}
