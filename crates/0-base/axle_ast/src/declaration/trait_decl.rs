//! Trait declarations — the named, open capability contract.
//!
//! A `trait` names the method signatures a type must provide, optionally
//! with a default body. A type satisfies it through its `:` supertype list,
//! or, for a type declared elsewhere, through a module-level
//! `impl Trait for Type` block (`trait_impl`).

use axle_diagnostics::Span;

use super::annotation::Annotation;
use super::function::{GenericParam, HasGenericParams, Parameter};
use crate::statement::Block;
use crate::types::AxleType;

/// `trait Name<...> : Super1, Super2 { … }`.
#[derive(Debug, Clone)]
pub struct TraitDecl {
    pub name: String,
    pub generic_params: Vec<GenericParam>,
    /// Capabilities a conforming type must also satisfy.
    pub supertraits: Vec<AxleType>,
    /// Method signatures, each optionally carrying a default body.
    pub methods: Vec<TraitMethod>,
    pub annotations: Vec<Annotation>,
    /// Span of the trait identifier (LSP goto-definition / outline).
    pub span: Span,
}

impl HasGenericParams for TraitDecl {
    fn generic_params(&self) -> &[GenericParam] {
        &self.generic_params
    }
}

/// A type-level pattern — the left side of a `match type` arm. Sema decides
/// which `<...>` arguments of a constructor pattern are fresh binders.
#[derive(Debug, Clone)]
pub enum TypePattern {
    /// An exact type or a constructor pattern binding type variables:
    /// `i32`, `User`, `Vec<E>`, `HashMap<K, V>`, `T?`.
    Type(AxleType),
    /// A `|`-separated alternation: `i8 | i16 | i32 | i64`.
    AnyOf(Vec<AxleType>),
    /// `_` — the catch-all, lowest specificity.
    Wildcard,
    /// `_ where Self: A + B` — a blanket guarded by trait bounds.
    WildcardWhere(Vec<AxleType>),
}

/// One method on a trait: a required signature, optionally with a default
/// body shared by every implementer that does not override it.
#[derive(Debug, Clone)]
pub struct TraitMethod {
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    /// Exception types the method may throw.
    pub throws: Vec<AxleType>,
    /// `Some` when the trait supplies a default body.
    pub default_body: Option<Block>,
    pub span: Span,
}
