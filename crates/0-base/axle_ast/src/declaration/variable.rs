//! Variable declarations.
//!
//! `Mutability` and `OwnershipKind` live in `axle_common::lang` so
//! `axle_codegen` (L3) can stamp them on synthesised HIR nodes
//! without reaching into `axle_ast` (L1). Re-exported here.

pub use axle_common::lang::{Mutability, OwnershipKind};

use axle_diagnostics::Span;

use crate::expression::Expression;
use crate::types::AxleType;

#[derive(Debug, Clone)]
pub struct VariableDecl {
    pub name: String,
    pub var_type: Option<AxleType>,
    pub initializer: Option<Expression>,
    pub mutability: Mutability,
    pub is_shared: bool,
    pub is_atomic: bool,
    pub is_volatile: bool,
    pub span: Span,
}

/// One name bound by a destructuring declaration, with the span of the
/// name itself — a diagnostic about the third binding must underline the
/// third name, not the whole statement.
#[derive(Debug, Clone)]
pub struct DestructureBinding {
    pub name: String,
    pub span: Span,
}

/// `let (a, b) = expr;` — several names bound from one tuple value.
///
/// A shape of its own rather than a [`VariableDecl`] carrying a list,
/// because the three things a single declaration may leave out are here
/// all decided: there is no type annotation (each name's type is the
/// element's), there is no uninitialised form (there would be nothing to
/// take apart), and the initialiser is evaluated exactly once however
/// many names it feeds.
#[derive(Debug, Clone)]
pub struct DestructureDecl {
    /// The names, left to right. Positional: `bindings[i]` takes
    /// element `i`.
    pub bindings: Vec<DestructureBinding>,
    pub initializer: Expression,
    /// `let` binds mutably, `const` immutably — the same choice a
    /// single-name declaration makes, applied to every name at once.
    pub mutability: Mutability,
    pub span: Span,
}
