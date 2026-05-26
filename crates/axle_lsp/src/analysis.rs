//! Full compilation pipeline condensed to one call.
//!
//! [`analyze_once`] owns the document's [`SourceMap`] — every emitted
//! [`axle_diagnostics::Span`] in the resulting HIR / errors therefore
//! references the same [`SourceId`] the caller gets back, so
//! `source_map.span_to_lsp_range(span)` is well-formed.
//!
//! The pipeline runs start-to-finish on every call. A salsa layer
//! would cache this — see `.claude/docs/specs/12-TOOLING-LSP.md`
//! §7-10 for the target architecture. Until that lands, re-running
//! the full pipeline is fast enough for files under ~1 kLOC.

use axle_diagnostics::{SourceId, SourceMap};
use axle_hir::span_index::SpanIndex;
use axle_hir::HirProgram;
use axle_lexer::{tokenize_with_source, LexError};
use axle_parser::ParseError;
use axle_sema::SemanticError;
use std::path::PathBuf;

/// Successful analysis: HIR + span index ready for hover / goto-def.
#[derive(Debug, Clone)]
pub struct Analysis {
    pub hir: HirProgram,
    pub span_index: SpanIndex,
}

/// All stage outputs a handler might care about.
#[derive(Debug, Clone, Default)]
pub struct AnalysisReport {
    pub source_map: SourceMap,
    pub source_id: SourceId,
    pub lex_errors: Vec<LexError>,
    pub parse_errors: Vec<ParseError>,
    pub semantic_errors: Vec<SemanticError>,
    /// `Some` iff every stage succeeded.
    pub analysis: Option<Analysis>,
}

impl AnalysisReport {
    /// `true` if the report contains no errors at any stage.
    pub fn is_clean(&self) -> bool {
        self.lex_errors.is_empty()
            && self.parse_errors.is_empty()
            && self.semantic_errors.is_empty()
    }
}

/// Run the full pipeline against `source`. The path string is used
/// for the [`SourceMap`] entry so diagnostics carry human-readable
/// filenames (the LSP normally passes the document URI path).
pub fn analyze_once(source: &str, path: &str) -> AnalysisReport {
    let mut source_map = SourceMap::new();
    let source_id = source_map.add_file(PathBuf::from(path), source.to_string());

    let tokens = match tokenize_with_source(source, source_id) {
        Ok(t) => t,
        Err(lex_errors) => {
            return AnalysisReport {
                source_map,
                source_id,
                lex_errors,
                ..Default::default()
            };
        }
    };

    let program = match axle_parser::parse(tokens) {
        Ok(p) => p,
        Err(parse_errors) => {
            return AnalysisReport {
                source_map,
                source_id,
                parse_errors,
                ..Default::default()
            };
        }
    };

    let stdlib = crate::stdlib::stdlib().clone();
    let opts = axle_sema::AnalyzeOptions::with_stdlib(&stdlib)
        .with_inline_trivial(false)
        .with_require_main(false);
    match axle_sema::analyze_with_opts(&program, opts) {
        Ok(hir) => {
            let span_index = SpanIndex::build(&hir);
            AnalysisReport {
                source_map,
                source_id,
                analysis: Some(Analysis { hir, span_index }),
                ..Default::default()
            }
        }
        Err(semantic_errors) => AnalysisReport {
            source_map,
            source_id,
            semantic_errors,
            ..Default::default()
        },
    }
}
