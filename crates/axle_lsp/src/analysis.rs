//! Full compilation pipeline condensed to one call.
//!
//! [`analyze_once`] owns the document's [`SourceMap`] — every emitted
//! [`axle_diagnostics::Span`] in the resulting HIR / errors therefore
//! references the same [`SourceId`] the caller gets back, so
//! `source_map.span_to_lsp_range(span)` is well-formed.
//!
//! The pipeline runs start-to-finish on every call. A salsa layer
//! would cache this — see `.claude/docs/specs/12-TOOLING-LSP.md`
//! for the target architecture. Re-running the full pipeline is fast
//! enough for files under ~1 kLOC.

use axle_diagnostics::{SourceId, SourceMap, Span};
use axle_hir::span_index::SpanIndex;
use axle_hir::HirProgram;
use axle_lexer::{tokenize_with_source, LexError};
use axle_parser::ParseError;
use axle_project::ProjectModel;
use axle_sema::SemanticError;
use std::path::{Path, PathBuf};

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

/// Canonicalise for comparing the active path against unit file paths;
/// falls back to the raw path when it can't be canonicalised yet.
fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Project-aware analysis. Assembles `active`'s whole compilation unit
/// (entry + imported siblings + path dependencies), lexes/parses each
/// file under its own [`SourceId`] into one shared [`SourceMap`], merges
/// the declarations into a single program, and runs sema once — so
/// `use crate::…` resolves and goto/hover work across files. The active
/// file is served from `active_text` (its unsaved buffer); siblings are
/// read from disk.
///
/// Falls back to [`analyze_once`] on the active buffer alone when the
/// unit can't be assembled or the active file itself doesn't parse, so a
/// broken sibling never blanks the active file's own diagnostics.
pub fn analyze_project(model: &ProjectModel, active: &Path, active_text: &str) -> AnalysisReport {
    let active_canon = canon(active);
    let read = |p: &Path| -> std::io::Result<String> {
        if canon(p) == active_canon {
            Ok(active_text.to_string())
        } else {
            std::fs::read_to_string(p)
        }
    };
    let extra = [active.to_path_buf()];
    let files = match axle_project::compilation_unit(model, &extra, &read) {
        Ok(f) if !f.is_empty() => f,
        _ => return analyze_once(active_text, active.to_string_lossy().as_ref()),
    };

    let mut source_map = SourceMap::new();
    let mut active_id: Option<SourceId> = None;
    let mut active_parsed = false;
    let mut lex_errors = Vec::new();
    let mut parse_errors = Vec::new();
    let mut declarations = Vec::new();
    for uf in &files {
        let is_active = canon(&uf.path) == active_canon;
        let sid = source_map.add_file(uf.path.clone(), uf.original.clone());
        if is_active {
            active_id = Some(sid);
        }
        match tokenize_with_source(&uf.sema_source, sid) {
            Ok(tokens) => match axle_parser::parse(tokens) {
                Ok(mut program) => {
                    declarations.append(&mut program.declarations);
                    active_parsed |= is_active;
                }
                Err(errs) => parse_errors.extend(errs),
            },
            Err(errs) => lex_errors.extend(errs),
        }
    }

    // No active id, or the active file itself failed to parse → give clean
    // single-file diagnostics rather than sema noise from a partial unit.
    let Some(source_id) = active_id else {
        return analyze_once(active_text, active.to_string_lossy().as_ref());
    };
    if !active_parsed {
        return analyze_once(active_text, active.to_string_lossy().as_ref());
    }

    let program = axle_ast::Program::new(declarations, Span::new(0, 0));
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
                lex_errors,
                parse_errors,
                analysis: Some(Analysis { hir, span_index }),
                ..Default::default()
            }
        }
        Err(semantic_errors) => AnalysisReport {
            source_map,
            source_id,
            lex_errors,
            parse_errors,
            semantic_errors,
            ..Default::default()
        },
    }
}
