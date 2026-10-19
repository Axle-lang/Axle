//! Trait declarations — the named, open capability contract.
//!
//! A `trait` names a set of method signatures (a *capability*) that any
//! type may satisfy: structurally by shape, or explicitly via
//! `class T : Trait`. It is the unifying surface of the type system —
//! usable as a static bound `<T: Trait>` (monomorphised, zero-cost) or,
//! when dyn-compatible, as a `dyn Trait` runtime object. It is the **sole**
//! capability-contract declaration.
//!
//! A method may carry a **default body** (shared by every implementer);
//! a signature-only method is a required obligation. The central
//! `impl Self { Type -> … }` table (the trait's home implementations for
//! the types it owns) is captured separately once the type-pattern
//! grammar lands.

use axle_diagnostics::Span;

use super::annotation::Annotation;
use super::function::{GenericParam, HasGenericParams, Parameter};
use crate::expression::Expression;
use crate::statement::Block;
use crate::types::AxleType;

/// `trait Name<...> : Super1, Super2 { method signatures + defaults }`.
#[derive(Debug, Clone)]
pub struct TraitDecl {
    pub name: String,
    pub generic_params: Vec<GenericParam>,
    /// Supertraits (`trait Display : Show { … }`): capabilities a
    /// conforming type must also satisfy. Listed after `:`.
    pub supertraits: Vec<AxleType>,
    /// Method signatures, each optionally carrying a default body.
    pub methods: Vec<TraitMethod>,
    /// The central `impl Self { Type => … }` table — the trait's home
    /// implementations for the types it owns (primitives, stdlib). Empty
    /// when the trait declares no table.
    pub impl_self: Vec<ImplSelfBranch>,
    /// Annotations written above this declaration — see [`crate::ClassDecl`]
    /// for why the item carries its own copy.
    pub annotations: Vec<Annotation>,
    /// Span of the trait identifier in the source declaration (LSP
    /// goto-definition / outline land here).
    pub span: Span,
}

impl HasGenericParams for TraitDecl {
    fn generic_params(&self) -> &[GenericParam] {
        &self.generic_params
    }
}

/// A type-level pattern — the left side of an `impl Self` branch or a
/// `match type` arm. Sema decides which `<...>` arguments of a
/// constructor pattern are fresh binders versus concrete types.
#[derive(Debug, Clone)]
pub enum TypePattern {
    /// An exact type or a constructor pattern binding type variables:
    /// `i32`, `User`, `Vec<E>`, `HashMap<K, V>`, `T?`.
    Type(AxleType),
    /// A `|`-separated alternation: `i8 | i16 | i32 | i64`. Matches when
    /// the scrutinee equals any listed type — sugar for repeating one arm
    /// body across several types. Always holds two or more alternatives
    /// (a single type parses as `Type`).
    AnyOf(Vec<AxleType>),
    /// `_` — the catch-all, lowest specificity.
    Wildcard,
    /// `_ where Self: A + B` — a blanket guarded by trait bounds.
    WildcardWhere(Vec<AxleType>),
}

/// One branch of a trait's central `impl Self { … }` table.
#[derive(Debug, Clone)]
pub struct ImplSelfBranch {
    pub pattern: TypePattern,
    pub body: ImplSelfBody,
    pub span: Span,
}

/// The right side of an `impl Self` branch (forms A + B fused).
#[derive(Debug, Clone)]
pub enum ImplSelfBody {
    /// `Type => functionName` — delegation; desugars to
    /// `g(this, <method params>)` (form B).
    Delegate(String),
    /// `Type => expr` — an inline expression body (form A).
    Expr(Expression),
    /// `Type => { … }` — an inline block body (form A).
    Block(Block),
    /// `Type => unsupported "msg"` — compile-time failure branch.
    Unsupported(String),
}

/// One method on a trait: a required signature, optionally with a
/// default body shared by every implementer that does not override it.
#[derive(Debug, Clone)]
pub struct TraitMethod {
    pub name: String,
    pub params: Vec<Parameter>,
    pub return_type: AxleType,
    /// Exception types the method may throw (classes extending Exception).
    pub throws: Vec<AxleType>,
    /// `Some` when the trait supplies a default body (offered free to
    /// implementers); `None` for a required, signature-only method.
    pub default_body: Option<Block>,
    pub span: Span,
}
