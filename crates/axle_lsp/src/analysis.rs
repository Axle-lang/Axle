//! Re-analysis pipeline for an open document.
//!
//! L.0 only wires the full pipeline (tokenize → parse → analyze) and
//! surfaces the outcome as a coarse [`AnalysisOutcome`]. Debounce and
//! incremental re-lowering belong to L.2+.

use axle_ast::{tokenize_with_source, LexError};
use axle_common::{SourceId, SourceMap};
use axle_hir::HirProgram;
use axle_parser::ParseError;
use axle_sema::SemanticError;
use std::path::PathBuf;

/// Result of running the full analysis chain on a document.
///
/// Each stage has a distinct error variant so the LSP can decide how
/// to present them — e.g., render lex errors with the raw byte span
/// while sema errors already carry a [`axle_common::Span`] with a
/// [`SourceId`].
pub enum AnalysisOutcome {
    Ok(HirProgram),
    LexErrors(Vec<LexError>),
    ParseErrors(Vec<ParseError>),
    SemanticErrors(Vec<SemanticError>),
}

/// Re-run the full pipeline against `source`, registering the
/// document in a fresh [`SourceMap`] so emitted spans carry the
/// correct [`SourceId`].
///
/// Returns the [`SourceId`] alongside the outcome so the caller can
/// correlate future span→range lookups (the map itself is discarded;
/// a future refactor may thread a shared map through the server).
pub fn analyze_once(source: &str, path: &str) -> (SourceId, AnalysisOutcome) {
    let mut source_map = SourceMap::new();
    let source_id = source_map.add_file(PathBuf::from(path), source.to_string());

    let tokens = match tokenize_with_source(source, source_id) {
        Ok(t) => t,
        Err(e) => return (source_id, AnalysisOutcome::LexErrors(e)),
    };

    let program = match axle_parser::parse(tokens) {
        Ok(p) => p,
        Err(e) => return (source_id, AnalysisOutcome::ParseErrors(e)),
    };

    match axle_sema::analyze_with_stdlib(&program, crate::stdlib::stdlib().clone()) {
        Ok(hir) => (source_id, AnalysisOutcome::Ok(hir)),
        Err(e) => (source_id, AnalysisOutcome::SemanticErrors(e)),
    }
}
