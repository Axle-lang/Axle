//! Render compiler errors as `lsp_types::Diagnostic`.
//!
//! Every stage's error type exposes a `Span`; converting to an LSP
//! range goes through [`axle_diagnostics::SourceMap::span_to_lsp_range`].
//! Spans that can't be mapped (anonymous source id, or offsets past
//! the buffer end) fall back to a zero-length range at the document
//! origin — better than dropping the diagnostic.

use crate::analysis::AnalysisReport;
use axle_diagnostics::source::LspRange;
use axle_diagnostics::{SourceId, Span};
use axle_parser::ParseError;
use axle_sema::{SemanticError, SemanticErrorData};
use tower_lsp::lsp_types::{
    Diagnostic, DiagnosticSeverity, DiagnosticTag, NumberOrString, Position, Range,
};

const AXLE_SOURCE: &str = "axle";

/// Collect every stage's errors into a single diagnostic list.
pub fn collect(report: &AnalysisReport) -> Vec<Diagnostic> {
    let mut out = Vec::with_capacity(
        report.lex_errors.len() + report.parse_errors.len() + report.semantic_errors.len(),
    );
    for e in &report.lex_errors {
        out.push(lex_to_diagnostic(e, report));
    }
    for e in &report.parse_errors {
        out.push(parse_to_diagnostic(e, report));
    }
    for e in &report.semantic_errors {
        out.push(semantic_to_diagnostic(e, report));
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
            out.push(lex_to_diagnostic(e, report));
        }
    }
    for e in &report.parse_errors {
        if e.span.source() == source {
            out.push(parse_to_diagnostic(e, report));
        }
    }
    for e in &report.semantic_errors {
        if e.span.source() == source {
            out.push(semantic_to_diagnostic(e, report));
        }
    }
    // Editor lints (unused / prefer-const) — only when sema succeeded, so
    // the usage walk runs on a well-formed HIR.
    if let Some(analysis) = &report.analysis {
        for lint in crate::lints::collect(&analysis.hir, source) {
            out.push(lint_to_diagnostic(&lint, report));
        }
    }
    out
}

fn lint_to_diagnostic(lint: &crate::lints::Lint, report: &AnalysisReport) -> Diagnostic {
    Diagnostic {
        range: range_of(&lint.span, report),
        severity: Some(lint.severity),
        code: Some(NumberOrString::String(lint.code.to_string())),
        code_description: None,
        source: Some(AXLE_SOURCE.into()),
        message: lint.message.clone(),
        related_information: None,
        tags: lint.unnecessary.then(|| vec![DiagnosticTag::UNNECESSARY]),
        data: None,
    }
}

fn lex_to_diagnostic(e: &axle_lexer::LexError, report: &AnalysisReport) -> Diagnostic {
    Diagnostic {
        range: range_of(&e.span, report),
        severity: Some(DiagnosticSeverity::ERROR),
        code: None,
        code_description: None,
        source: Some(AXLE_SOURCE.into()),
        message: e.message.clone(),
        related_information: None,
        tags: None,
        data: None,
    }
}

fn parse_to_diagnostic(e: &ParseError, report: &AnalysisReport) -> Diagnostic {
    let message = match &e.hint {
        Some(h) => format!("{}\n  hint: {}", e.message, h),
        None => e.message.clone(),
    };
    Diagnostic {
        range: range_of(&e.span, report),
        severity: Some(DiagnosticSeverity::ERROR),
        code: None,
        code_description: None,
        source: Some(AXLE_SOURCE.into()),
        message,
        related_information: None,
        tags: None,
        data: None,
    }
}

fn semantic_to_diagnostic(e: &SemanticError, report: &AnalysisReport) -> Diagnostic {
    let message = match &e.hint {
        Some(h) => format!("{}\n  hint: {}", e.message, h),
        None => e.message.clone(),
    };
    Diagnostic {
        range: range_of(&e.span, report),
        severity: Some(DiagnosticSeverity::ERROR),
        code: Some(NumberOrString::String(e.code.stable_id().to_string())),
        code_description: None,
        source: Some(AXLE_SOURCE.into()),
        message,
        related_information: None,
        // Sema errors are never `Unnecessary` / `Deprecated`; only the
        // LSP lints (see `lint_to_diagnostic`) carry tags.
        tags: None,
        // Round-trip the structured payload through the client so
        // `code_actions` builds quick fixes off typed fields instead of
        // re-parsing the rendered message. `None` payloads stay absent.
        data: encode_data(&e.data),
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

fn range_of(span: &Span, report: &AnalysisReport) -> Range {
    report
        .source_map
        .span_to_lsp_range(*span)
        .map(lsp_range_to_tower)
        .unwrap_or_else(|| Range {
            start: Position::new(0, 0),
            end: Position::new(0, 0),
        })
}

fn lsp_range_to_tower(r: LspRange) -> Range {
    Range {
        start: Position::new(r.start.line, r.start.character),
        end: Position::new(r.end.line, r.end.character),
    }
}
