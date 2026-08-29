//! Declaration AST nodes — top-level functions, types, use
//! directives, and their associated metadata.
//!
//! The `Declaration` struct carries span, id, and annotations.
//! Every concrete shape lives in a thematic submodule:
//! [`function`], [`variable`], [`struct_decl`], [`class`],
//! [`trait_decl`], [`enum_decl`], [`type_alias`], [`use_decl`],
//! [`annotation`], [`extern_abi`].

mod annotation;
mod class;
mod enum_decl;
mod extern_abi;
mod function;
mod struct_decl;
mod trait_decl;
mod type_alias;
mod use_decl;
mod variable;

#[cfg(test)]
mod tests;

pub use annotation::{has_marker, Annotation, AnnotationArg, PACKED};
pub use class::{ClassDecl, ClassMember, ConstructorDecl, WhenBlock};
pub use enum_decl::{EnumDecl, EnumVariant};
pub use extern_abi::{ExternAbi, ExternLink};
pub use function::{FunctionDecl, GenericParam, Parameter, ReceiverKind, SELF_RECEIVER_NAME};
pub use struct_decl::{StructDecl, StructField};
pub use trait_decl::{ImplSelfBody, ImplSelfBranch, TraitDecl, TraitMethod, TypePattern};
pub use type_alias::TypeAliasDecl;
pub use use_decl::{PathSegment, UseDecl, UseItem, UseTree};
pub use variable::{DestructureBinding, DestructureDecl, Mutability, OwnershipKind, VariableDecl};

use axle_common::NodeId;
use axle_diagnostics::Span;

/// How far a declaration reaches.
///
/// Four of the five name a **place**, nested: the declaring class, its
/// file, its crate, everywhere. [`Visibility::Protected`] is the one that
/// names a set of *types* instead — the declaring type and everything
/// that derives from it, whether by extending a class or implementing a
/// trait — so it is not comparable with `File` or `Crate` and is spelled
/// outside the `pub(…)` grammar for that reason.
///
/// The absence of a marker is [`Visibility::Private`]: the smallest scope
/// that encloses the declaration — its class for a member, its file for a
/// top-level item.
///
/// Unlike Java's, `protected` grants nothing to the file or the crate. If
/// a neighbour should see it too, that is `pub(file)` or `pub(crate)`,
/// written as well and read as such.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    /// No marker — the smallest scope enclosing the declaration.
    Private,
    /// `protected` — the declaring type and its derivations.
    Protected,
    /// `pub(file)` — every declaration in the same file.
    File,
    /// `pub(crate)` — every file of the declaring crate.
    Crate,
    /// `pub` — everywhere, other crates included.
    Public,
}

impl Visibility {
    /// Whether this item crosses the boundary of the **crate** that
    /// declares it — `pub`, and nothing else. The one place that answers
    /// it, so no consumer re-spells the comparison and drifts from what
    /// the keyword means.
    pub fn is_exported(self) -> bool {
        matches!(self, Visibility::Public)
    }

    /// Whether every file of the declaring crate may name this — `pub`
    /// and `pub(crate)`. `protected` is not among them: it answers a
    /// question about types, and a file is not one.
    pub fn reaches_crate(self) -> bool {
        matches!(self, Visibility::Public | Visibility::Crate)
    }

    /// Whether a sibling declaration in the same file may name this.
    /// Everything but the two that stop at the declaration itself.
    pub fn reaches_file(self) -> bool {
        self.reaches_crate() || matches!(self, Visibility::File)
    }
}

impl std::fmt::Display for Visibility {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The source spelling, so a diagnostic quotes what the author
        // would have to write to change the answer.
        let s = match self {
            Visibility::Private => "private",
            Visibility::Protected => "protected",
            Visibility::File => "pub(file)",
            Visibility::Crate => "pub(crate)",
            Visibility::Public => "pub",
        };
        f.write_str(s)
    }
}

/// Top-level or block-scoped declaration.
#[derive(Debug, Clone)]
pub struct Declaration {
    pub kind: DeclarationKind,
    pub span: Span,
    pub id: NodeId,
    pub annotations: Vec<Annotation>,
    /// Item-level visibility, stamped by the parser from an optional
    /// leading `pub`. [`Visibility::Private`] (crate-private) is the
    /// default; [`Visibility::Public`] marks an item exported across the
    /// crate boundary. Read by sema's workspace resolution to gate
    /// cross-crate access. `Protected` is never produced here (it is a
    /// field-only marker).
    pub visibility: Visibility,
}

impl Declaration {
    /// Construct a declaration with the default crate-private
    /// visibility. The parser overrides [`Declaration::visibility`] when
    /// a leading `pub` is present.
    pub fn new(kind: DeclarationKind, span: Span, id: NodeId) -> Self {
        Self {
            kind,
            span,
            id,
            annotations: vec![],
            visibility: Visibility::Private,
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

    /// trait Name<...> : Super { method signatures + defaults }
    Trait(TraitDecl),

    /// enum Name { variants }
    Enum(EnumDecl),

    /// type Alias = ExistingType;
    TypeAlias(TypeAliasDecl),

    /// use std::io::{X, Y as Z};
    ///
    /// Rust-style path-based import.
    Use(UseDecl),
}
