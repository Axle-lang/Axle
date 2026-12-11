//! Layer: L1 — Data / core — types and traits, no side effects.
//! Depends on: axle_common (L0), axle_diagnostics (L0).
//!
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
pub use axle_common::{DataInit, NodeId, VectorizeHint};
pub use axle_diagnostics::Span;
// Tokens are NOT re-exported here: making `axle_ast` (L1) depend on
// `axle_lexer` (L2) would be a layer violation flagged by
// `tools/watchdogs/check_layers.sh`. Downstream callers must import tokens
// directly from `axle_lexer`.
pub use declaration::{
    link_symbol, Annotation, AnnotationArg, ClassBody, ClassDecl, ClassMember, ConstructorDecl,
    Declaration, DeclarationKind, DestructorDecl, DestructureBinding, DestructureDecl, EnumDecl,
    EnumVariant, ExceptionDecl, ExternAbi, ExternBlockOrigin, ExternLink, FunctionDecl,
    GenericParam, Mutability, OwnershipKind, Parameter, RawConversion, ReceiverKind, ReservedSlot,
    StructDecl, StructField, TraitDecl, TraitImpl, TraitImplBody, TraitImplMethod, TraitMethod,
    TypeAliasDecl, TypePattern, VariableDecl, Visibility, WhenBlock, DERIVE, FLOAT, HEAT, INLINE,
    LAYOUT, LINK, LINK_FIELDS, LINK_SYMBOL, SELF_RECEIVER_NAME, TARGET, TRAIT_PATH_SEP, UPSERT,
    WAIT,
};
pub use expression::{
    BinaryOp, Expression, ExpressionKind, FieldInit, LambdaBody, LambdaParam, MatchTypeArm,
    MatchTypeBody, PrimitiveTypeName, StringPart, UnaryOp, MEMBER_BINDING_POWER,
    PREFIX_BINDING_POWER,
};
pub use pattern::{ForPattern, Pattern};
pub use program::Program;
pub use statement::{Block, CatchClause, MatchArm, ResourceDecl, Statement, StatementKind};
pub use types::{tuple_syntax, AxleType, TypeBound};
pub use visitor::{
    walk_annotation, walk_block, walk_class, walk_declaration, walk_enum, walk_expression,
    walk_function, walk_pattern, walk_program, walk_statement, walk_struct, walk_trait, walk_type,
    AstVisitor,
};
