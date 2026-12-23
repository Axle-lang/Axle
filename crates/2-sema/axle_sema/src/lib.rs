//! Layer: L2 — Analysis — pure functions over the L1 structures.
//! Depends on: axle_ast (L1), axle_common (L0), axle_diagnostics (L0), axle_hir (L1), axle_hir_exports (L1), axle_hir_core (L0), axle_sema_core (L2), axle_sema_lowering (L2), axle_sema_passes (L2).
//!
//! Semantic analysis: the public API and the driver.
//!
//! Entry: one `axle_ast::program::Program` per crate of the build. Exit: the stamped
//! `HirProgram` codegen reads, or the diagnostics the program earned. The
//! lowering is `axle_sema_lowering`, everything done to the HIR afterwards is
//! `axle_sema_passes`; this crate orders the two and gates the second on a
//! program the first left clean.

// Module docs use a hanging-indent style for list items where
// continuation lines align past the bullet column. Suppress
// clippy's `doc_overindented_list_items` lint at the crate level
// rather than reflowing the existing tables.
#![allow(clippy::doc_overindented_list_items)]

mod api;
pub(crate) mod driver;

pub use api::{declared_bindings, AnalyzeOptions, CrateInput};
pub use axle_sema_core::error::{
    ErrorCode, NameKind, SemanticError, SemanticErrorData, DEFAULT_PRIMARY_LABEL,
};
pub use axle_sema_core::options::{
    EntryPoint, HirDestination, OptionalPasses, TrivialInlining, UnreachedBodies,
};
pub use axle_sema_core::transform::Transform;
pub use axle_sema_lowering::lowering::{DeclaredBinding, DeclaredBindings};

pub use axle_common::NodeId;
pub use axle_hir::program::HirProgram;

use axle_ast::program::Program;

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
    api::build_hir_with_opts(program, opts)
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
    api::build_hir_recovering_with_opts(program, opts)
}

/// Workspace entry point — analyse N dependency-ordered crates into one
/// [`HirProgram`] with crate-aware name resolution, `pub` visibility,
/// and crate-mangled symbols. See
/// [`api::build_workspace_with_opts`].
pub fn analyze_workspace(
    crates: &[CrateInput],
    opts: AnalyzeOptions<'_>,
) -> SemanticResult<HirProgram> {
    api::build_workspace_with_opts(crates, opts)
}
