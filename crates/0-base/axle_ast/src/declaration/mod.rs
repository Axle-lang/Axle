//! Declaration AST nodes — top-level functions, types, use
//! directives, and their associated metadata.
//!
//! The `Declaration` struct carries span, id, and annotations.
//! Every concrete shape lives in a thematic submodule:
//! [`function`], [`variable`], [`struct_decl`], [`class`],
//! [`trait_decl`], [`trait_impl`], [`enum_decl`], [`type_alias`], [`use_decl`],
//! [`annotation`], [`extern_abi`], [`extern_block`].

mod annotation;
mod class;
mod enum_decl;
mod exception;
mod extern_abi;
mod extern_block;
mod function;
mod struct_decl;
mod trait_decl;
mod trait_impl;
mod type_alias;
mod use_decl;
mod variable;

#[cfg(test)]
mod tests;

pub use annotation::{
    link_symbol, Annotation, AnnotationArg, DERIVE, FLOAT, HEAT, INLINE, LAYOUT, LINK, LINK_FIELDS,
    LINK_SYMBOL, TARGET, UPSERT, WAIT,
};
pub use class::{ClassDecl, ClassMember, ConstructorDecl, DestructorDecl, WhenBlock};
pub use enum_decl::{EnumDecl, EnumVariant, RawConversion, RAW_CONVERSION};
pub use exception::ExceptionDecl;
pub use extern_abi::{ExternAbi, ExternLink};
pub use extern_block::EmptyExternBlock;
pub use function::{
    ExternBlockOrigin, FunctionDecl, GenericParam, HasGenericParams, Parameter, ReceiverKind,
    TraitBound, SELF_RECEIVER_NAME, TRAIT_PATH_SEP,
};
pub use struct_decl::{StructDecl, StructField};
pub use trait_decl::{TraitDecl, TraitMethod, TypePattern};
pub use trait_impl::{ReservedSlot, TraitImpl, TraitImplBody, TraitImplMethod};
pub use type_alias::TypeAliasDecl;
pub use use_decl::{PathSegment, UseDecl, UseItem, UseTree};
pub use variable::{DestructureBinding, DestructureDecl, Mutability, OwnershipKind, VariableDecl};

pub use axle_common::lang::Visibility;

use axle_common::NodeId;
use axle_diagnostics::Span;

use crate::types::AxleType;

/// Top-level or block-scoped declaration.
#[derive(Debug, Clone)]
pub struct Declaration {
    pub kind: DeclarationKind,
    /// The declaration's **start marker**: the span of its first token
    /// (annotations and `pub` included). Diagnostics point here, so a label
    /// underlines the item rather than a whole body.
    pub span: Span,
    /// The declaration's **extent**: from the same first token through its
    /// last one (`;`, or the closing `}` of a body).
    ///
    /// A consumer that reasons about the item as a region — the formatter,
    /// which attaches a trailing comment and counts the blank lines around
    /// it — needs the end; a start marker cannot give it.
    pub extent: Span,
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
    /// a leading `pub` is present, and [`Declaration::extent`] once it
    /// knows where the item ends.
    pub fn new(kind: DeclarationKind, span: Span, id: NodeId) -> Self {
        Self {
            kind,
            span,
            extent: span,
            id,
            annotations: vec![],
            visibility: Visibility::Private,
        }
    }

    /// What this declaration says with a class body, borrowed from whichever
    /// of the two kinds carries one. `None` for every other kind, which is a
    /// different answer from an empty body.
    pub fn class_body(&self) -> Option<ClassBody<'_>> {
        match &self.kind {
            DeclarationKind::Class(c) => Some(ClassBody {
                name: &c.name,
                base: c.base_class.as_ref(),
                traits: &c.traits,
                members: &c.members,
            }),
            DeclarationKind::Exception(e) => Some(ClassBody {
                name: &e.name,
                base: e.base.as_ref(),
                traits: &e.traits,
                members: &e.members,
            }),
            DeclarationKind::Function(_)
            | DeclarationKind::Variable(_)
            | DeclarationKind::Struct(_)
            | DeclarationKind::Trait(_)
            | DeclarationKind::Impl(_)
            | DeclarationKind::Enum(_)
            | DeclarationKind::TypeAlias(_)
            | DeclarationKind::Use(_) => None,
        }
    }
}

/// The parts a `class` and an `exception` declare alike, borrowed from either.
///
/// The two share a body grammar and differ in what may surround it, so a pass
/// whose subject is the body — the field layout, the method table, the
/// inheritance graph — takes this instead of one of the two nodes. Matching one
/// variant there is how a pass silently stops seeing the other.
#[derive(Debug, Clone, Copy)]
pub struct ClassBody<'a> {
    pub name: &'a str,
    /// The declared supertype: a class's base class, an exception's base
    /// exception. `None` when the declaration names none.
    pub base: Option<&'a AxleType>,
    /// The traits the `:` list names. Always empty in practice on the
    /// exception side, where sema refuses them (E0609).
    pub traits: &'a [AxleType],
    pub members: &'a [ClassMember],
}

impl ClassBody<'_> {
    /// The body's `static` fields — class-level storage, one slot for the
    /// class rather than one per instance, so they are excluded from the
    /// instance layout and registered as globals named `Class::FIELD`.
    ///
    /// A query about the body, so it lives on the body: every consumer that
    /// wants them otherwise re-spells the same `members.iter().filter_map(…)`
    /// over `ClassMember::Field`, and two spellings of one question drift the
    /// day a member kind is added.
    pub fn static_fields(&self) -> impl Iterator<Item = &StructField> {
        self.members.iter().filter_map(|m| match m {
            ClassMember::Field(f) if f.is_static => Some(f),
            _ => None,
        })
    }

    /// The `static` fields visible outside the declaring file — the ones a
    /// dependent crate may name. `pub(file)` and the unmarked rung are as
    /// private across a crate boundary as a `pub(file)` method is.
    pub fn public_static_fields(&self) -> impl Iterator<Item = &StructField> {
        self.static_fields()
            .filter(|f| f.visibility == Visibility::Public)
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

    /// class Name extends Base : Trait1, Trait2 { members }
    Class(ClassDecl),

    /// exception Name extends Base { members }
    ///
    /// Its own kind, not a flagged class: what a `catch` matches and what a
    /// method call dispatches on are two circuits, and the keyword is what
    /// separates them (`exception::ExceptionDecl`).
    Exception(ExceptionDecl),

    /// trait Name<...> : Super { method signatures + defaults }
    Trait(TraitDecl),

    /// impl Trait for Type { methods }
    ///
    /// Gives a type declared elsewhere — a primitive, `string`, a type of
    /// another crate — a trait of this crate.
    Impl(TraitImpl),

    /// enum Name { variants }
    Enum(EnumDecl),

    /// type Alias = ExistingType;
    TypeAlias(TypeAliasDecl),

    /// use std::io::{X, Y as Z};
    ///
    /// Path-based import: a module path, then one name or a braced list.
    Use(UseDecl),
}
