//! Render compiler errors as `lsp_types::Diagnostic`.
//!
//! Every stage's error type exposes a `Span`; converting to an LSP
//! range goes through [`axle_diagnostics::SourceMap::span_to_lsp_range`].
//! Spans that can't be mapped (anonymous source id, or offsets past
//! the buffer end) fall back to a zero-length range at the document
//! origin — better than dropping the diagnostic.

mod explained;
pub mod lints;

use tower_lsp::lsp_types::{
    CodeDescription, Diagnostic, DiagnosticRelatedInformation, DiagnosticSeverity, Location,
    NumberOrString, Position, Range, Url,
};

use axle_diagnostics::{SourceId, Span};

use axle_lexer::LexError;
use axle_parser::ParseError;
use axle_sema::{SemanticError, SemanticErrorData};

use crate::session::analysis::AnalysisReport;
use crate::session::conversions;
use crate::session::unresolved_import::UnresolvedImport;
use explained::ExplainedErrors;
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
/// Wire code carried by an import that leads nowhere (same rationale as
/// [`LEX_CODE`]).
const IMPORT_CODE: &str = "import";

/// The `code_description` link shared by every coded diagnostic.
fn error_docs() -> Option<CodeDescription> {
    Url::parse(ERROR_DOCS_URL)
        .ok()
        .map(|href| CodeDescription { href })
}

/// The diagnostics to publish for the file `source` of the analysed unit: the
/// errors located in it, then its lints.
pub fn collect_for_source(report: &AnalysisReport, source: SourceId) -> Vec<Diagnostic> {
    let lexed = report
        .lex_errors
        .iter()
        .filter(|e| e.span.source() == source)
        .map(|e| report.lex_diagnostic(e));
    let parsed = report
        .parse_errors
        .iter()
        .filter(|e| e.span.source() == source)
        .map(|e| report.parse_diagnostic(e));
    let explained = ExplainedErrors::of(report, source);
    let imports = explained
        .causes()
        .map(|cause| report.import_diagnostic(cause));
    let checked = explained
        .others
        .iter()
        .map(|e| report.semantic_diagnostic(e));

    // The lints walk the program, which exists only when sema accepted it.
    let lints = report
        .analysis
        .iter()
        .flat_map(|analysis| lints::collect(&analysis.hir, source, &report.semantic_errors))
        .map(|lint| report.lint_diagnostic(lint));

    let refused = lexed.chain(parsed).chain(imports).chain(checked);
    refused.chain(lints).collect()
}

/// The wire form of each stage's findings, built against the report's source
/// map so every span resolves in the file it belongs to.
impl AnalysisReport {
    fn lint_diagnostic(&self, lint: Lint) -> Diagnostic {
        Diagnostic {
            severity: Some(lint.finding.severity()),
            tags: lint.finding.tags(),
            ..self.diagnostic(&lint.span, lint.finding.code(), lint.message)
        }
    }

    fn lex_diagnostic(&self, e: &LexError) -> Diagnostic {
        self.diagnostic(&e.span, LEX_CODE, e.message.clone())
    }

    fn parse_diagnostic(&self, e: &ParseError) -> Diagnostic {
        self.diagnostic(
            &e.span,
            PARSE_CODE,
            with_hint(&e.message, e.hint.as_deref()),
        )
    }

    fn import_diagnostic(&self, import: &UnresolvedImport) -> Diagnostic {
        let message = with_hint(&import.message, Some(&import.hint));
        self.diagnostic(&import.at, IMPORT_CODE, message)
    }

    /// A sema error also carries its secondary labels ("declared `i32` here") as
    /// places to jump to, and its typed payload, which a quick fix reads instead
    /// of parsing the message.
    fn semantic_diagnostic(&self, e: &SemanticError) -> Diagnostic {
        let message = with_hint(&e.message, e.hint.as_deref());
        Diagnostic {
            related_information: self.related_from_labels(&e.labels),
            data: encode_data(&e.data),
            ..self.diagnostic(&e.span, e.code.stable_id(), message)
        }
    }

    /// An error of this server at `span`, linked to the error catalogue.
    fn diagnostic(&self, span: &Span, code: &str, message: String) -> Diagnostic {
        Diagnostic {
            range: self.range_of(span),
            severity: Some(DiagnosticSeverity::ERROR),
            code: Some(NumberOrString::String(code.to_string())),
            code_description: error_docs(),
            source: Some(AXLE_SOURCE.into()),
            message,
            ..Diagnostic::default()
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

fn with_hint(message: &str, hint: Option<&str>) -> String {
    match hint {
        Some(hint) => format!("{message}\n  hint: {hint}"),
        None => message.to_string(),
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
