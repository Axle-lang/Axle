//! Abstract Syntax Tree definitions for Axle language.
//!
//! This crate defines all AST node types and fundamental types used throughout
//! the compiler pipeline.

pub mod declaration;
pub mod expression;
pub mod node_id;
pub mod pattern;
pub mod span;
pub mod statement;
pub mod types;
pub mod visitor;

// Re-export commonly used types
pub use declaration::{
    Annotation, AnnotationArg, ClassDecl, ClassMember, ConstructorDecl, Declaration,
    DeclarationKind, EnumDecl, EnumVariant, FunctionDecl, GenericParam, ImportDecl, ImportItem,
    InterfaceDecl, InterfaceMethod, Mutability, Parameter, Program, StructDecl, StructField,
    TypeAliasDecl, VariableDecl,
};
pub use expression::{
    BinaryOp, Expression, ExpressionKind, FieldInit, LambdaBody, LambdaParam, StringPart, UnaryOp,
};
pub use node_id::NodeId;
pub use pattern::{ForPattern, Pattern};
pub use span::Span;
pub use statement::{
    Block, CatchClause, MatchArm, ResourceDecl, Statement, StatementKind, SwitchCase,
};
pub use types::AxleType;
pub use visitor::{
    walk_block, walk_class, walk_declaration, walk_enum, walk_expression, walk_function,
    walk_interface, walk_pattern, walk_program, walk_statement, walk_struct, walk_type,
    AstVisitor,
};
