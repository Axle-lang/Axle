//! Abstract Syntax Tree definitions for Axle language.
//!
//! This crate defines all AST node types and fundamental types used throughout
//! the compiler pipeline.

pub mod declaration;
pub mod expression;
pub mod pattern;
pub mod program;
pub mod statement;
pub mod types;
pub mod visitor;

// Re-export commonly used types
pub use axle_common::{NodeId, VectorizeHint};
pub use axle_diagnostics::Span;
// Tokens are NOT re-exported here: making `axle_ast` (L1) depend on
// `axle_lexer` (L2) would be a layer violation flagged by
// `tools/check_layers.sh`. Downstream callers must import tokens
// directly from `axle_lexer`.
pub use declaration::{
    Annotation, AnnotationArg, ClassDecl, ClassMember, ConstructorDecl, Declaration,
    DeclarationKind, EnumDecl, EnumVariant, FunctionDecl, GenericParam, ImplBlockDecl,
    InterfaceDecl, InterfaceMethod, Mutability, OwnershipKind, Parameter, StructDecl, StructField,
    TypeAliasDecl, VariableDecl, Visibility,
};
pub use expression::{
    BinaryOp, Expression, ExpressionKind, FieldInit, LambdaBody, LambdaParam, StringPart, UnaryOp,
};
pub use pattern::{ForPattern, Pattern};
pub use program::Program;
pub use statement::{
    Block, CatchClause, MatchArm, ResourceDecl, Statement, StatementKind, SwitchCase,
};
pub use types::AxleType;
pub use visitor::{
    walk_annotation, walk_block, walk_class, walk_declaration, walk_enum, walk_expression,
    walk_function, walk_interface, walk_pattern, walk_program, walk_statement, walk_struct,
    walk_type, AstVisitor,
};
