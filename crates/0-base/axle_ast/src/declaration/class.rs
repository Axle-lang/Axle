//! Class declarations, their members, and constructors.

use super::function::{FunctionDecl, GenericParam, Parameter};
use super::struct_decl::StructField;
use crate::statement::Block;
use crate::types::AxleType;
use axle_diagnostics::Span;

#[derive(Debug, Clone)]
pub struct ClassDecl {
    pub name: String,
    pub base_class: Option<AxleType>,
    pub traits: Vec<AxleType>,
    pub members: Vec<ClassMember>,
    pub generic_params: Vec<GenericParam>,
    /// Conditional method groups: `when T: Ord { … }` — methods that
    /// exist on an instantiation only when the gated type parameter
    /// satisfies the listed bounds. Empty for a non-generic class or one
    /// with no `when` block. Sema's bound-verification pass gates them.
    pub when_blocks: Vec<WhenBlock>,
    pub is_exception: bool,
    /// `native class Name { … }` — the layout is the C one, so nothing may
    /// reorder its fields or fold a child into it. What `native fn` is to a
    /// call, this is to a layout: a declaration that the shape belongs to the
    /// other side of the boundary and is not the compiler's to improve.
    pub is_native: bool,
}

/// A `when T: A + B { fn … }` conditional-method group inside a generic
/// class body. The methods are available only on instantiations whose
/// `type_param` argument satisfies every bound.
#[derive(Debug, Clone)]
pub struct WhenBlock {
    pub type_param: String,
    pub bounds: Vec<String>,
    pub methods: Vec<FunctionDecl>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ClassMember {
    Field(StructField),
    Method(FunctionDecl),
    Constructor(ConstructorDecl),
    Destructor(Block),
}

#[derive(Debug, Clone)]
pub struct ConstructorDecl {
    pub params: Vec<Parameter>,
    /// Exception types the constructor may raise, declared with the
    /// `! E1, E2` error set after the parameter list. A `new X(...)`
    /// expression propagates these to its caller exactly like a call.
    pub throws: Vec<AxleType>,
    pub body: Block,
}
