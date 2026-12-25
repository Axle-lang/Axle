//! Class declarations, their members, and constructors.

use axle_diagnostics::Span;

use super::annotation::Annotation;
use super::extern_abi::ExternAbi;
use super::function::{
    trait_bounds, FunctionDecl, GenericParam, HasGenericParams, Parameter, TraitBound,
};
use super::struct_decl::StructField;
use crate::statement::Block;
use crate::types::AxleType;

#[derive(Debug, Clone)]
pub struct ClassDecl {
    pub name: String,
    /// The base class `extends` names, if any.
    pub base_class: Option<AxleType>,
    /// The traits the `:` list names.
    pub traits: Vec<AxleType>,
    pub members: Vec<ClassMember>,
    pub generic_params: Vec<GenericParam>,
    /// Conditional method groups: `when T is Ord { … }` — methods that
    /// exist on an instantiation only when the gated type parameter
    /// satisfies the listed bounds. Empty for a non-generic class or one
    /// with no `when` block. Sema's bound-verification pass gates them.
    pub when_blocks: Vec<WhenBlock>,
    /// `extern "C" class Name { … }` — the layout is that ABI's, so nothing
    /// may reorder its fields or fold a child into it. What the marker is to a
    /// call, it is here to a layout: a declaration that the shape belongs to
    /// the other side of the boundary and is not the compiler's to improve.
    pub extern_abi: Option<ExternAbi>,
    /// Annotations written above this declaration.
    ///
    /// Also present on the enclosing [`crate::declaration::Declaration`]; kept here so a
    /// consumer holding only the `ClassDecl` — the stdlib build's metadata
    /// prediscovery, sema's type lowering — reads them the same way, and so a
    /// class is no different from a struct, which has carried its own since the
    /// beginning.
    pub annotations: Vec<Annotation>,
}

impl HasGenericParams for ClassDecl {
    fn generic_params(&self) -> &[GenericParam] {
        &self.generic_params
    }
}

/// A `when T is A + B { fn … }` conditional-method group inside a generic
/// class body. The methods are available only on instantiations whose
/// `type_param` argument satisfies every bound.
#[derive(Debug, Clone)]
pub struct WhenBlock {
    pub type_param: String,
    /// The trait names of the bound list, as [`GenericParam::constraints`] is.
    pub bounds: Vec<String>,
    /// The type arguments written on each bound, index-aligned with
    /// [`Self::bounds`]; see [`GenericParam::constraint_args`].
    pub bound_args: Vec<Vec<AxleType>>,
    pub methods: Vec<FunctionDecl>,
    pub span: Span,
}

impl WhenBlock {
    /// The bound list as written, in order.
    pub fn bound_list(&self) -> impl Iterator<Item = TraitBound<'_>> {
        trait_bounds(&self.bounds, &self.bound_args)
    }
}

#[derive(Debug, Clone)]
pub enum ClassMember {
    Field(StructField),
    Method(FunctionDecl),
    Constructor(ConstructorDecl),
    Destructor(DestructorDecl),
}

/// A `drop() { … }` member.
#[derive(Debug, Clone)]
pub struct DestructorDecl {
    /// From the member's first token — an annotation or `drop` — through the
    /// body. The body's own span starts at `{`, which is where the member's
    /// trivia is drained; a consumer that measures the blank lines above it
    /// or attaches a trailing comment needs the member's region.
    pub span: Span,
    pub body: Block,
}

#[derive(Debug, Clone)]
pub struct ConstructorDecl {
    /// From the member's first token — an annotation or the class's name —
    /// through the body. See [`DestructorDecl::span`].
    pub span: Span,
    pub params: Vec<Parameter>,
    /// Exception types the constructor may raise, declared with the
    /// `! E1, E2` error set after the parameter list. A `new X(...)`
    /// expression propagates these to its caller exactly like a call.
    pub throws: Vec<AxleType>,
    pub body: Block,
}
