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
pub use axle_common::{NodeId, Span};
// Single source of truth: axle_lexer defines tokens, axle_ast re-exports them
pub use axle_lexer::{tokenize, tokenize_with_source, LexError, SpannedToken, Token};
pub use declaration::{
    Annotation, AnnotationArg, ClassDecl, ClassMember, ConstructorDecl, Declaration,
    DeclarationKind, EnumDecl, EnumVariant, ExportItem, FunctionDecl, GenericParam, ImplBlockDecl,
    ImportDecl, ImportItem, InterfaceDecl, InterfaceMethod, Mutability, OwnershipKind, Parameter,
    StructDecl, StructField, TypeAliasDecl, VariableDecl, Visibility,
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
