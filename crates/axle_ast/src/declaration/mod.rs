//! Declaration AST nodes — top-level functions, types, imports, and
//! their associated metadata.
//!
//! The `Declaration` struct carries span, id, annotations, and the
//! `is_export` flag. Every concrete declaration shape lives in a
//! thematic submodule: [`function`], [`variable`], [`struct_decl`],
//! [`class`], [`interface`], [`enum_decl`], [`type_alias`], [`import`],
//! [`annotation`], [`impl_block`].

mod annotation;
mod class;
mod enum_decl;
mod function;
mod impl_block;
mod import;
mod interface;
mod struct_decl;
mod type_alias;
mod use_decl;
mod variable;

#[cfg(test)]
mod tests;

pub use annotation::{Annotation, AnnotationArg};
pub use class::{ClassDecl, ClassMember, ConstructorDecl};
pub use enum_decl::{EnumDecl, EnumVariant};
pub use function::{FunctionDecl, GenericParam, Parameter};
pub use impl_block::ImplBlockDecl;
pub use import::{ExportItem, ImportDecl, ImportItem};
pub use interface::{InterfaceDecl, InterfaceMethod};
pub use struct_decl::{StructDecl, StructField};
pub use type_alias::TypeAliasDecl;
pub use use_decl::{PathSegment, UseDecl, UseItem, UseTree};
pub use variable::{Mutability, OwnershipKind, VariableDecl};

use axle_common::{NodeId, Span};

/// Field visibility: public, private, or protected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Private,
    Protected,
}

/// Top-level or block-scoped declaration.
#[derive(Debug, Clone)]
pub struct Declaration {
    pub kind: DeclarationKind,
    pub span: Span,
    pub id: NodeId,
    pub annotations: Vec<Annotation>,
    pub is_export: bool,
}

impl Declaration {
    pub fn new(kind: DeclarationKind, span: Span, id: NodeId) -> Self {
        Self {
            kind,
            span,
            id,
            annotations: vec![],
            is_export: false,
        }
    }
}

#[derive(Debug, Clone)]
pub enum DeclarationKind {
    /// function name(params) : ReturnType throws Exception1, Exception2 { body }
    Function(FunctionDecl),

    /// var name: Type = value;
    Variable(VariableDecl),

    /// struct Name { fields }
    Struct(StructDecl),

    /// class Name extends Base implements I1, I2 { members }
    Class(ClassDecl),

    /// interface Name { methods }
    Interface(InterfaceDecl),

    /// enum Name { variants }
    Enum(EnumDecl),

    /// type Alias = ExistingType;
    TypeAlias(TypeAliasDecl),

    /// import { X, Y } from "module";
    Import(ImportDecl),

    /// use std::io::{X, Y as Z};
    ///
    /// Rust-style path-based import; lives in parallel with `Import`
    /// during the migration tracked in
    /// `.claude/audit/AXLE_IMPORTS_MIGRATION_ROADMAP.md`.
    Use(UseDecl),

    /// export { X, Y };
    ExportList(Vec<ExportItem>),

    /// impl TypeName { methods }
    ImplBlock(ImplBlockDecl),
}
