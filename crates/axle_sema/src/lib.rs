/// Semantic Analysis (Phase 04)
///
/// Performs four passes on the AST:
/// 1. Declaration collection: gather all function/struct/class/etc declarations
/// 2. Type checking: verify type consistency for statements and expressions
/// 3. Type inference: infer types for `let x : auto = expr` without explicit annotations
/// 4. Exception checking: validate throws are caught or declared
pub mod analyzer;
pub mod declaration_index;
pub mod error;
pub mod ir;
pub mod messages;
pub mod node_registry;
pub mod stdlib_loader;
pub mod symbol_table;
pub mod type_inference;
pub mod types;
pub mod validation;

#[cfg(test)]
mod tests;

pub use analyzer::Analyzer;
pub use analyzer::imports::{ImportSource, parse_import_source};
pub use axle_common::{NodeId, NodeKey};
pub use error::{ErrorCode, SemanticError};
pub use ir::TypedProgram;
pub use node_registry::{ExprKey, NodeRegistry};
pub use symbol_table::{Scope, ScopeKind, Symbol, SymbolKind, SymbolTable};
pub use types::TypeChecker;

use axle_ast::Program;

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
    let mut analyzer = Analyzer::new();
    analyzer.analyze(program)
}
