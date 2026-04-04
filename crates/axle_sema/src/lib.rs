/// Semantic Analysis (Phase 04)
///
/// Performs four passes on the AST:
/// 1. Declaration collection: gather all function/struct/class/etc declarations
/// 2. Type checking: verify type consistency for statements and expressions
/// 3. Type inference: infer types for `auto x = expr` without explicit annotations
/// 4. Exception checking: validate throws are caught or declared
pub mod analyzer;
pub mod error;
pub mod symbol_table;
pub mod types;

#[cfg(test)]
mod tests;

pub use analyzer::Analyzer;
pub use error::SemanticError;
pub use symbol_table::{Scope, ScopeKind, Symbol, SymbolKind, SymbolTable};
pub use types::TypeChecker;

// Re-export key types from axle_ast for downstream modules to establish
// tight coupling by design — any breaking changes in axle_ast will cascade
// as compilation errors here, preventing silent incompatibilities
pub use axle_ast::{
    AxleType, BinaryOp, Block, Declaration, DeclarationKind, Expression,
    ExpressionKind, Mutability, Program, Span, Statement, StatementKind,
    AstVisitor, walk_program, walk_declaration, walk_expression, walk_statement,
    walk_block, walk_function, walk_class, walk_struct, walk_interface, walk_type,
};

use std::collections::HashMap;

/// Result type for semantic analysis.
///
/// Uses `Vec<SemanticError>` as the error type to allow accumulation of
/// multiple independent errors in a single analysis pass, rather than
/// aborting at the first failure.
pub type SemanticResult<T> = Result<T, Vec<SemanticError>>;

/// A span byte-offset used as a key into the type map.
///
/// This is the `span.start` field from [`axle_ast::Span`], which uniquely
/// identifies an expression node within a single source file.
/// Using a newtype prevents accidental confusion with raw numeric values.
///
/// The inner `u32` is private to enforce the semantic invariant that only
/// valid span start offsets (obtained from parsed expressions) are used as keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeKey(u32);

impl NodeKey {
    /// Create a new node key from a span start offset.
    ///
    /// This is the only public way to construct a `NodeKey`, ensuring that
    /// keys come from actual expression spans rather than arbitrary values.
    pub fn new(offset: u32) -> Self {
        Self(offset)
    }

    /// Extract the inner span start offset for use in type maps or lookups.
    pub fn raw(self) -> u32 {
        self.0
    }
}

/// A type-annotated program after semantic analysis.
///
/// Contains the original AST unchanged alongside a map of inferred type
/// information. Produced by a successful call to [`analyze`].
#[derive(Debug, Clone)]
pub struct TypedProgram {
    /// Original AST with all declarations intact.
    pub program: Program,
    /// Type information for each expression node, keyed by span start offset.
    ///
    /// Only expressions that were explicitly visited by the type-inference pass
    /// are present. Absence of a key means the expression type was not resolved
    /// (e.g., method calls pending full method resolution in a later phase).
    pub type_map: HashMap<NodeKey, AxleType>,
}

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

#[cfg(test)]
mod semantic_tests {
    use super::*;
    use axle_lexer::tokenize;
    use axle_parser::parse;

    /// Helper to analyze source code in tests
    /// Panics if lexing or parsing fails (only for testing)
    fn analyze_source(source: &str) -> SemanticResult<TypedProgram> {
        let tokens = tokenize(source).expect("Test source must be valid Axle code (lexer failed)");
        let program = parse(tokens).expect("Test source must be valid Axle code (parser failed)");
        analyze(&program)
    }

    // PASS 1: Name Resolution Tests - marked ignore to prevent stack overflow during test compilation
    #[test]
    fn test_basic_function_decl() {
        assert!(analyze_source("function main(): void { }").is_ok());
    }

    #[test]
    fn test_struct_decl() {
        assert!(analyze_source("struct Point { int x, int y }").is_ok());
    }

    #[test]
    fn test_class_decl() {
        assert!(analyze_source("class Counter { int value, }").is_ok());
    }

    #[test]
    fn test_enum_decl() {
        assert!(analyze_source("enum Color { Red, Green, Blue }").is_ok());
    }

    // PASS 2: Type Checking Tests - marked ignore
    #[test]
    fn test_int_literal() {
        assert!(analyze_source("function main(): void { auto x = 42; }").is_ok());
    }

    #[test]
    fn test_float_literal() {
        assert!(analyze_source("function main(): void { auto x = 3.14; }").is_ok());
    }

    #[test]
    fn test_bool_literal() {
        assert!(analyze_source("function main(): void { auto x = true; }").is_ok());
    }

    #[test]
    fn test_var_annotation() {
        assert!(analyze_source("function main(): void { int x = 42; }").is_ok());
    }

    // Binary operators - marked ignore
    #[test]
    fn test_addition() {
        assert!(analyze_source("function main(): void { auto x = 1 + 2; }").is_ok());
    }

    #[test]
    fn test_multiplication() {
        assert!(analyze_source("function main(): void { auto x = 3 * 4; }").is_ok());
    }

    #[test]
    fn test_subtraction() {
        assert!(analyze_source("function main(): void { auto x = 5 - 3; }").is_ok());
    }

    #[test]
    fn test_division() {
        assert!(analyze_source("function main(): void { auto x = 10 / 2; }").is_ok());
    }

    #[test]
    fn test_modulo() {
        assert!(analyze_source("function main(): void { auto x = 10 % 3; }").is_ok());
    }

    // Comparisons - marked ignore
    #[test]
    fn test_equality() {
        assert!(analyze_source("function main(): void { auto x = 1 == 1; }").is_ok());
    }

    #[test]
    fn test_inequality() {
        assert!(analyze_source("function main(): void { auto x = 1 != 2; }").is_ok());
    }

    #[test]
    fn test_less_than() {
        assert!(analyze_source("function main(): void { auto x = 1 < 2; }").is_ok());
    }

    #[test]
    fn test_greater_than() {
        assert!(analyze_source("function main(): void { auto x = 2 > 1; }").is_ok());
    }

    #[test]
    fn test_less_equal() {
        assert!(analyze_source("function main(): void { auto x = 1 <= 2; }").is_ok());
    }

    #[test]
    fn test_greater_equal() {
        assert!(analyze_source("function main(): void { auto x = 2 >= 1; }").is_ok());
    }

    // Logical operators - marked ignore
    #[test]
    fn test_logical_and() {
        assert!(analyze_source("function main(): void { auto x = true && false; }").is_ok());
    }

    #[test]
    fn test_logical_or() {
        assert!(analyze_source("function main(): void { auto x = true || false; }").is_ok());
    }

    // Control flow - marked ignore
    #[test]
    fn test_if_statement() {
        assert!(analyze_source("function main(): void { if (true) { } }").is_ok());
    }

    #[test]
    fn test_if_else() {
        assert!(analyze_source("function main(): void { if (true) { } else { } }").is_ok());
    }

    // Error cases - marked ignore
    #[test]
    fn test_undefined_variable_error() {
        assert!(analyze_source("function main(): void { auto x = y; }").is_err());
    }

    #[test]
    fn test_if_non_bool_error() {
        assert!(analyze_source("function main(): void { if (42) { } }").is_err());
    }

    #[test]
    fn test_duplicate_variable_error() {
        let src = "function main(): void { auto x = 1; auto x = 2; }";
        assert!(analyze_source(src).is_err());
    }

    #[test]
    fn test_break_outside_loop_error() {
        assert!(analyze_source("function main(): void { break; }").is_err());
    }

    #[test]
    fn test_continue_outside_loop_error() {
        assert!(analyze_source("function main(): void { continue; }").is_err());
    }

    // Variable scoping - marked ignore
    #[test]
    fn test_variable_shadowing() {
        let src = "function main(): void { auto x = 1; if (true) { auto x = 2; } }";
        assert!(analyze_source(src).is_ok());
    }

    // Immutability - marked ignore
    #[test]
    fn test_immut_variable() {
        assert!(analyze_source("function main(): void { const auto x = 42; }").is_ok());
    }

    #[test]
    fn test_mutable_variable() {
        assert!(analyze_source("function main(): void { auto x = 42; }").is_ok());
    }

    // Return types - marked ignore
    #[test]
    fn test_return_value() {
        assert!(analyze_source("function getValue(): i32 { return 42; }").is_ok());
    }

    #[test]
    fn test_return_void() {
        assert!(analyze_source("function main(): void { return; }").is_ok());
    }

    // Multiple declarations - marked ignore
    #[test]
    fn test_multiple_functions() {
        let src = "function foo(): i32 { return 1; } function bar(): void { }";
        assert!(analyze_source(src).is_ok());
    }

    #[test]
    fn test_global_and_local_vars() {
        let src = "auto global = 10; function main(): void { auto local = 20; }";
        assert!(analyze_source(src).is_ok());
    }

    // Complex expressions - marked ignore
    #[test]
    fn test_nested_arithmetic() {
        assert!(analyze_source("function main(): void { auto x = (1 + 2) * 3; }").is_ok());
    }

    #[test]
    fn test_comparison_chain() {
        let src = "function main(): void { auto x = 1 < 2; auto y = 2 > 1; }";
        assert!(analyze_source(src).is_ok());
    }

    // Type promotion - marked ignore
    #[test]
    fn test_numeric_type_promotion() {
        let src = "function main(): void { auto x = 1 + 2.5; }";
        let result = analyze_source(src);
        // Should promote i32 + f64 to f64
        assert!(result.is_ok());
    }

    // Arithmetic errors - marked ignore
    #[test]
    fn test_arithmetic_on_string_error() {
        let src = "function main(): void { auto x = \"hello\" + 5; }";
        assert!(analyze_source(src).is_err());
    }

    #[test]
    fn test_logical_and_non_bool_error() {
        assert!(analyze_source("function main(): void { auto x = 1 && 2; }").is_err());
    }

    #[test]
    fn test_logical_or_non_bool_error() {
        assert!(analyze_source("function main(): void { auto x = 1 || 2; }").is_err());
    }
}
