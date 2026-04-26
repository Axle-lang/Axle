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
pub use axle_common::NodeId;
pub use axle_diagnostics::Span;
// Tokens used to be re-exported from `axle_lexer` here, which made
// `axle_ast` (L1) depend on `axle_lexer` (L2) — a layer violation
// flagged by `tools/check_layers.sh`. Vague 6 of the rearchitecture
// removed the re-export; downstream callers now import directly
// from `axle_lexer`.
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
