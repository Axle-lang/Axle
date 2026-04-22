//! Semantic analysis (Phase 04).
//!
//! Single-pass HIR-first pipeline: every diagnostic is emitted
//! either by a pre-registration walker (`preregister_ids`) or by
//! one of the HIR-based checks (`ownership_check`, `exception_check`,
//! `type_check`, `escape`). Audit v5 Phase L retired the legacy
//! `Analyzer` / `SymbolTable` / `pass1_declare` scaffolding — the
//! HIR builder now owns the whole pipeline end-to-end.

pub mod error;
pub mod hir_builder;
pub mod span_index;
pub mod types;

#[cfg(test)]
mod tests;

pub use axle_common::NodeId;
pub use axle_hir::TypedProgram;
pub use error::{ErrorCode, SemanticError};
pub use types::TypeChecker;

use axle_ast::Program;
use axle_hir::stdlib_metadata::StdlibMetadata;

/// Result type for semantic analysis.
///
/// Uses `Vec<SemanticError>` as the error type so multiple independent
/// errors can surface in a single analysis pass rather than aborting
/// on the first failure.
pub type SemanticResult<T> = Result<T, Vec<SemanticError>>;

/// Analyze a user program with no stdlib metadata. Prefer
/// [`analyze_with_stdlib`] when the caller owns the real
/// `stdlib_meta.bin` blob.
pub fn analyze(program: &Program) -> SemanticResult<TypedProgram> {
    let hir = hir_builder::build_hir(program)?;
    Ok(TypedProgram::new(program.clone()).with_hir(hir))
}

/// Analyze a program against the caller-supplied stdlib metadata
/// (audit §6.4). Production entry point for `axle_cli` once it
/// `include_bytes!`s the real `stdlib_meta.bin`.
pub fn analyze_with_stdlib(
    program: &Program,
    metadata: StdlibMetadata,
) -> SemanticResult<TypedProgram> {
    let hir = hir_builder::build_hir_with_stdlib(program, &metadata)?;
    Ok(TypedProgram::new(program.clone()).with_hir(hir))
}

/// Analyze a stdlib `.axle` source file. Behaves like [`analyze`]
/// except the HIR builder suppresses `E0014` for implicit exception
/// types (`IOException`, …) that are referenced in `throws` clauses
/// but not declared in the same file. Call this from the
/// `axle_stdlib` build script instead of [`analyze`].
pub fn analyze_stdlib_module(program: &Program) -> SemanticResult<TypedProgram> {
    let hir = hir_builder::build_hir_for_stdlib(program)?;
    Ok(TypedProgram::new(program.clone()).with_hir(hir))
}
