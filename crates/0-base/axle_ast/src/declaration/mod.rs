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

use std::fmt::{self, Display, Formatter};

use axle_common::NodeId;
use axle_diagnostics::Span;

/// How far a declaration reaches.
///
/// Four of the five name a **place**, nested: the declaring class, its
/// file, its crate, everywhere. [`Visibility::Derived`] is the one that
/// names a set of *types* instead — the declaring type and everything
/// that derives from it, whether by extending a class or implementing a
/// trait — so it is not comparable with `File` or `Crate`.
///
/// The absence of a marker is [`Visibility::Private`]: the smallest scope
/// that encloses the declaration — its class for a member, its file for a
/// top-level item.
///
/// `pub(derived)` grants nothing to the file or the crate. A neighbour
/// that should see it too is `pub(file)` or `pub(crate)`, written as
/// well and read as such.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Visibility {
    /// No marker — the smallest scope enclosing the declaration.
    #[default]
    Private,
    /// `pub(derived)` — the declaring type and its derivations.
    Derived,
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

    /// The keyword an author writes for this rung, or `None` for the one
    /// that has none — the absence of a marker *is* how `Private` is
    /// spelled. Anything that re-emits source reads it here, so a rung
    /// added to the ladder cannot be silently dropped by a printer that
    /// only knew about `pub`.
    pub fn marker(self) -> Option<&'static str> {
        match self {
            Visibility::Private => None,
            Visibility::Derived => Some("pub(derived)"),
            Visibility::File => Some("pub(file)"),
            Visibility::Crate => Some("pub(crate)"),
            Visibility::Public => Some("pub"),
        }
    }
}

impl Display for Visibility {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        // The source spelling, so a diagnostic quotes what the author
        // would have to write to change the answer. The unmarked rung has
        // no spelling, and saying so is the honest rendering — naming a
        // `private` keyword the language does not have would send the
        // reader looking for one.
        let s = match self {
            Visibility::Private => "unmarked",
            Visibility::Derived => "pub(derived)",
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
    /// leading marker. [`Visibility::Private`] is the default;
    /// [`Visibility::Public`] marks an item exported across the crate
    /// boundary. Read by sema's workspace resolution to gate cross-crate
    /// access.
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
