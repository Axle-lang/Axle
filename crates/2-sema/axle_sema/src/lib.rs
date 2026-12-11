//! Layer: L2 — Analysis — pure functions over the L1 structures.
//! Depends on: axle_ast (L1), axle_common (L1), axle_diagnostics (L1), axle_hir (L1), axle_hir_facts (L2), axle_sema_base (L2), axle_sema_kernel (L0).
//!
//! Semantic analysis (Phase 04).
//!
//! Single-pass HIR-first pipeline: every diagnostic is emitted
//! either by a pre-registration walker (`preregister_ids`) or by
//! one of the HIR-based checks under `hir_checks`.

// Module docs use a hanging-indent style for list items where
// continuation lines align past the bullet column. Suppress
// clippy's `doc_overindented_list_items` lint at the crate level
// rather than reflowing the existing tables.
#![allow(clippy::doc_overindented_list_items)]

pub(crate) mod driver;
pub(crate) mod hir_analyses;
pub(crate) mod hir_builder;
pub(crate) mod hir_checks;
pub(crate) mod hir_passes;
pub(crate) mod pass;

#[cfg(test)]
mod tests;

pub(crate) use axle_sema_base::assignability;
pub(crate) use axle_sema_base::error;
pub(crate) use axle_sema_base::int_eval;
pub use axle_sema_base::{ErrorCode, NameKind, SemanticError, SemanticErrorData};
pub use hir_builder::annotation::DeclaredBinding;
pub use hir_builder::{
    declared_bindings, AnalyzeOptions, CrateInput, DeclaredBindings, EntryPoint, OptionalPasses,
    TrivialInlining, UnreachedBodies,
};
pub use hir_passes::transform::Transform;

use axle_ast::Program;
pub use axle_common::NodeId;
pub use axle_hir::HirProgram;

/// Result type for semantic analysis.
///
/// Uses `Vec<SemanticError>` as the error type so multiple independent
/// errors can surface in a single analysis pass rather than aborting
/// on the first failure.
pub type SemanticResult<T> = Result<T, Vec<SemanticError>>;

/// Unified entry point. Configure the run via [`AnalyzeOptions`] —
/// [`AnalyzeOptions::for_user`] for the standard CLI/codegen path,
/// [`AnalyzeOptions::for_stdlib`] when compiling a stdlib `.axle`
/// source, [`AnalyzeOptions::with_stdlib`] to feed the deserialised
/// `stdlib_meta.bin` blob.
pub fn analyze_with_opts(
    program: &Program,
    opts: AnalyzeOptions<'_>,
) -> SemanticResult<HirProgram> {
    hir_builder::build_hir_with_opts(program, opts)
}

/// Like [`analyze_with_opts`] but **always** returns the lowered HIR,
/// paired with any diagnostics — even when the program does not compile.
/// For read-only tooling (the LSP) so hover / go-to-definition / completion
/// keep working on a mid-edit file with transient errors. The HIR may carry
/// `HirType::Error` nodes and lacks the late analysis stamps, so it must
/// never reach codegen while the error list is non-empty.
pub fn analyze_recovering(
    program: &Program,
    opts: AnalyzeOptions<'_>,
) -> (HirProgram, Vec<SemanticError>) {
    hir_builder::build_hir_recovering_with_opts(program, opts)
}

/// Workspace entry point — analyse N dependency-ordered crates into one
/// [`HirProgram`] with crate-aware name resolution, `pub` visibility,
/// and crate-mangled symbols. See
/// `hir_builder::build_workspace_with_opts`.
pub fn analyze_workspace(
    crates: &[CrateInput],
    opts: AnalyzeOptions<'_>,
) -> SemanticResult<HirProgram> {
    hir_builder::build_workspace_with_opts(crates, opts)
}
