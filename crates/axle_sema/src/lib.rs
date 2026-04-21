/// Semantic Analysis (Phase 04, post-audit V4 §18 G.6).
///
/// Pipeline:
/// 1. Declaration collection — gather all top-level declarations.
/// 2. HIR construction — `hir_builder` lowers the AST to typed HIR
///    and runs every type / ownership / exception diagnostic inline.
///
/// The historical `ir/` shim that re-exported `TypedProgram` etc.
/// from `axle_hir` was retired in G.6.5; consumers now import from
/// `axle_hir` directly, and `TypedProgram` is re-exported below for
/// the remaining in-crate callers.
pub mod analyzer;
pub mod error;
pub mod hir_builder;
pub mod span_index;
pub mod symbol_table;
pub mod types;

#[cfg(test)]
mod tests;

pub use analyzer::Analyzer;
pub use analyzer::imports::{ImportSource, parse_import_source};
pub use axle_common::NodeId;
pub use axle_hir::TypedProgram;
pub use error::{ErrorCode, SemanticError};
pub use symbol_table::{Scope, ScopeKind, Symbol, SymbolKind, SymbolTable};
pub use types::TypeChecker;

use axle_ast::Program;
use axle_hir::stdlib_metadata::StdlibMetadata;

/// Result type for semantic analysis.
///
/// Uses `Vec<SemanticError>` as the error type to allow accumulation of
/// multiple independent errors in a single analysis pass, rather than
/// aborting at the first failure.
pub type SemanticResult<T> = Result<T, Vec<SemanticError>>;

/// Main entry point for semantic analysis
///
/// Performs four passes on the AST:
/// 1. Declaration collection: gather all function/struct/class/etc declarations
/// 2. Type checking: verify type consistency for statements and expressions
/// 3. Type inference: infer types for untyped variable declarations
/// 4. Exception checking: validate throws are caught or declared
pub fn analyze(program: &Program) -> SemanticResult<TypedProgram> {
    let mut analyzer = Analyzer::new()?;
    analyzer.analyze(program)
}

/// Analyze a program with the caller-supplied stdlib metadata
/// (audit §6.4). Equivalent to [`analyze`] except the HIR builder
/// consumes `metadata` instead of the inline fallback — the
/// preferred entry point for `axle_cli` once it `include_bytes!`s
/// the real `stdlib_meta.bin` produced by `axle_stdlib`'s build
/// script. The legacy passes still run unchanged; the metadata
/// path only reaches the builder today.
pub fn analyze_with_stdlib(
    program: &Program,
    metadata: StdlibMetadata,
) -> SemanticResult<TypedProgram> {
    let mut analyzer = Analyzer::new()?;
    analyzer.analyze_with_stdlib(program, metadata)
}

/// Analyze a stdlib `.axle` source file. Behaves like [`analyze`] except the
/// HIR builder suppresses E0014 for implicit exception types (IOException, …)
/// that are referenced in `throws` clauses but not declared in the same file.
/// Call this from the `axle_stdlib` build script instead of [`analyze`].
pub fn analyze_stdlib_module(program: &Program) -> SemanticResult<TypedProgram> {
    let mut analyzer = Analyzer::new()?;
    analyzer.is_stdlib_module = true;
    analyzer.analyze(program)
}
